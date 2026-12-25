//! Drive ext-image-copy-capture by hand on the private display. Each stdin
//! line is one command and every protocol event is printed. With an output
//! number, and maybe "cursor", it takes one screenshot and leaves.
#[path = "test-connection.rs"]
mod connection;
use rustix::event::{PollFd, PollFlags, poll};
use std::{error::Error, fs::File, io, io::Read, os::fd::AsFd, os::unix::fs::FileExt};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum,
    backend::WaylandError,
    delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_output::WlOutput,
        wl_registry,
        wl_shm::{Format, WlShm},
        wl_shm_pool::WlShmPool,
    },
};
use wayland_protocols::ext::{
    image_capture_source::v1::client::{
        ext_image_capture_source_v1::ExtImageCaptureSourceV1 as Source,
        ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1 as Sources,
    },
    image_copy_capture::v1::client::{
        ext_image_copy_capture_frame_v1::{self as frame, ExtImageCopyCaptureFrameV1 as Frame},
        ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1 as Manager, Options},
        ext_image_copy_capture_session_v1::{
            self as session, ExtImageCopyCaptureSessionV1 as Session,
        },
    },
};

const OFFSET: i32 = 128;
fn stride(width: i32) -> i32 {
    width * 4 + 64
}

#[derive(Default)]
struct Client {
    size: (i32, i32),
    file: Option<File>,
    /// Size of the attached buffer.
    image: (i32, i32),
    ready: bool,
    frame: Option<Frame>,
}

delegate_noop!(Client: ignore WlShm);
delegate_noop!(Client: WlShmPool);
delegate_noop!(Client: ignore WlBuffer);
delegate_noop!(Client: ignore WlOutput);
delegate_noop!(Client: Sources);
delegate_noop!(Client: Source);
delegate_noop!(Client: Manager);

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

impl Dispatch<Session, ()> for Client {
    fn event(
        client: &mut Self,
        _: &Session,
        event: session::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            session::Event::BufferSize { width, height } => {
                client.size = (width as i32, height as i32);
                println!("size {width} {height}");
            }
            session::Event::Stopped => println!("stopped"),
            session::Event::Done => println!("done"),
            _ => {}
        }
    }
}

impl Dispatch<Frame, ()> for Client {
    fn event(
        client: &mut Self,
        _: &Frame,
        event: frame::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            frame::Event::Ready => {
                // Count the pixels that are not black, to notice a lock.
                let mut file = client.file.as_ref().unwrap();
                let mut data = Vec::new();
                io::Seek::rewind(&mut file).unwrap();
                file.read_to_end(&mut data).unwrap();
                let (w, h) = client.image;
                let (mut lit, mut hash) = (0, 0x811c_9dc5_u32);
                for y in 0..h {
                    let start = (OFFSET + y * stride(w)) as usize;
                    for pixel in data[start..start + 4 * w as usize].chunks(4) {
                        lit += usize::from(pixel[..3] != [0; 3]);
                        // FNV-1a over red, green and blue, to compare elsewhere.
                        for byte in [pixel[2], pixel[1], pixel[0]] {
                            hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
                        }
                    }
                }
                client.ready = true;
                println!("ready {lit}");
                println!("hash {hash:08x}");
            }
            frame::Event::Failed { reason } => println!("failed {reason:?}"),
            frame::Event::Transform {
                transform: WEnum::Value(transform),
            } => println!("transform {transform:?}"),
            _ => {}
        }
    }
}

struct Tools {
    shm: WlShm,
    sources: Sources,
    manager: Manager,
    outputs: Vec<WlOutput>,
}

impl Tools {
    fn session(&self, options: Options, index: usize, qh: &QueueHandle<Client>) -> Session {
        let source = self.sources.create_source(&self.outputs[index], qh, ());
        let session = self.manager.create_session(&source, options, qh, ());
        source.destroy();
        session
    }

    /// A buffer that starts away from the pool's origin, with padded rows.
    fn buffer(
        &self,
        client: &mut Client,
        (w, h): (i32, i32),
        qh: &QueueHandle<Client>,
    ) -> WlBuffer {
        let (stride, offset) = (stride(w), OFFSET);
        let length = offset + stride * h;
        let fd = rustix::fs::memfd_create("wadi-test", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
        let file = File::from(fd);
        file.set_len(length as u64).unwrap();
        let pool = self.shm.create_pool(file.as_fd(), length, qh, ());
        let buffer = pool.create_buffer(offset, w, h, stride, Format::Xrgb8888, qh, ());
        pool.destroy();
        client.file = Some(file);
        client.image = (w, h);
        buffer
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let conn = connection::private_connection()?;
    let (globals, mut queue) = registry_queue_init::<Client>(&conn)?;
    let qh = queue.handle();
    let registry = globals.registry();
    let tools = Tools {
        shm: globals.bind(&qh, 1..=1, ())?,
        sources: globals.bind(&qh, 1..=1, ())?,
        manager: globals.bind(&qh, 1..=1, ())?,
        outputs: globals
            .contents()
            .clone_list()
            .iter()
            .filter(|g| g.interface == "wl_output")
            .map(|g| registry.bind(g.name, 1, &qh, ()))
            .collect(),
    };
    let mut client = Client::default();
    let mut args = std::env::args().skip(1);
    if let Some(index) = args.next() {
        let options = if args.next().is_some() {
            Options::PaintCursors
        } else {
            Options::empty()
        };
        let session = tools.session(options, index.parse()?, &qh);
        queue.roundtrip(&mut client)?;
        let frame = session.create_frame(&qh, ());
        let size = client.size;
        frame.attach_buffer(&tools.buffer(&mut client, size, &qh));
        frame.capture();
        while !client.ready {
            queue.blocking_dispatch(&mut client)?;
        }
        return Ok(());
    }
    let mut session = tools.session(Options::empty(), 0, &qh);
    let stdin = io::stdin();
    loop {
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
        if fds[0].revents().is_empty() {
            drop(guard);
        } else {
            match guard.read() {
                Err(WaylandError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => {}
                result => drop(result?),
            }
        }
        if !input {
            continue;
        }
        let mut bytes = [0; 4096];
        let count = rustix::io::read(&stdin, &mut bytes)?;
        if count == 0 {
            return Ok(());
        }
        for command in std::str::from_utf8(&bytes[..count])?.lines() {
            match command {
                "output-0" | "output-1" | "cursor" => {
                    session.destroy();
                    let index = usize::from(command == "output-1");
                    let options = if command == "cursor" {
                        Options::PaintCursors
                    } else {
                        Options::empty()
                    };
                    session = tools.session(options, index, &qh);
                }
                "bad-option" => {
                    tools.session(Options::from_bits_retain(64), 0, &qh);
                }
                "duplicate" => {
                    session.create_frame(&qh, ());
                    session.create_frame(&qh, ());
                }
                "drop-frame" => {
                    if let Some(frame) = client.frame.take() {
                        frame.destroy();
                    }
                }
                "drop-session" => session.destroy(),
                "again" => client.frame.as_ref().ok_or("no frame")?.capture(),
                "capture" | "small" | "empty" | "damage" | "truncate" => {
                    if let Some(old) = client.frame.take() {
                        old.destroy();
                    }
                    let frame = session.create_frame(&qh, ());
                    let (w, h) = client.size;
                    if command != "empty" {
                        let size = if command == "small" {
                            (w, h - 1)
                        } else {
                            (w, h)
                        };
                        let buffer = tools.buffer(&mut client, size, &qh);
                        frame.attach_buffer(&buffer);
                    }
                    if command == "truncate" {
                        // The host must survive memory that disappears.
                        let file = client.file.as_ref().unwrap();
                        file.write_at(&[1], 0)?;
                        file.set_len(0)?;
                    }
                    frame.damage_buffer(if command == "damage" { -1 } else { 0 }, 0, w, h);
                    frame.capture();
                    client.frame = Some(frame);
                }
                _ => return Err(format!("unexpected command {command:?}").into()),
            }
            let _ = session.id();
        }
    }
}
