//! One window that can start a drag and take one, on the private compositor.
//! Arguments are its color and the version of the data devices. Each stdin line
//! is a command. It prints what the devices, offers and sources report.
#[path = "test-buffer.rs"]
mod buffer;
#[path = "test-connection.rs"]
mod connection;
use std::{
    error::Error,
    io::{BufRead, Read, Write},
    os::fd::AsFd,
    sync::mpsc,
    time::Duration,
};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, WEnum, delegate_noop, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_callback::{self, WlCallback},
        wl_compositor::WlCompositor,
        wl_data_device::{self as device, WlDataDevice as Device},
        wl_data_device_manager::{DndAction, WlDataDeviceManager as Manager},
        wl_data_offer::{self as offer, WlDataOffer as Offer},
        wl_data_source::{self as source, WlDataSource as Source},
        wl_keyboard::{self, WlKeyboard},
        wl_pointer::{self, WlPointer},
        wl_registry,
        wl_seat::WlSeat,
        wl_shm::WlShm,
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::xdg::shell::client::{
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::XdgToplevel,
    xdg_wm_base::{self, XdgWmBase},
};

const TEXT: &str = "text/plain";

#[derive(Default)]
struct Client {
    paint: bool,
    press: u32,
    enter: u32,
    focus: u32,
    offer: Option<Offer>,
    /// Answer at once, as real apps do.
    auto: Option<(DndAction, DndAction)>,
}
delegate_noop!(Client: WlCompositor);
delegate_noop!(Client: Manager);
delegate_noop!(Client: ignore WlSeat);
delegate_noop!(Client: ignore WlShm);
delegate_noop!(Client: WlShmPool);
delegate_noop!(Client: ignore WlBuffer);
delegate_noop!(Client: ignore WlSurface);

macro_rules! events {
    ($interface:ty, $data:ty, |$client:pat_param, $proxy:pat_param, $event:pat_param| $body:expr) => {
        impl Dispatch<$interface, $data> for Client {
            fn event(
                $client: &mut Self,
                $proxy: &$interface,
                $event: <$interface as wayland_client::Proxy>::Event,
                _: &$data,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                $body
            }
        }
    };
}
events!(wl_registry::WlRegistry, GlobalListContents, |_, _, _| {});
events!(XdgToplevel, (), |_, _, _| {});
events!(XdgWmBase, (), |_, base, event| {
    if let xdg_wm_base::Event::Ping { serial } = event {
        base.pong(serial);
    }
});
events!(XdgSurface, (), |client, xdg, event| {
    if let xdg_surface::Event::Configure { serial } = event {
        xdg.ack_configure(serial);
        client.paint = true;
    }
});
events!(WlKeyboard, (), |client, _, event| {
    if let wl_keyboard::Event::Enter { serial, .. } = event {
        client.focus = serial;
    }
});
events!(WlCallback, (), |_, _, event| {
    if let wl_callback::Event::Done { .. } = event {
        println!("frame");
    }
});
events!(WlPointer, (), |client, _, event| {
    match event {
        wl_pointer::Event::Enter { .. } => println!("pointer enter"),
        wl_pointer::Event::Motion { .. } => println!("pointer motion"),
        wl_pointer::Event::Leave { .. } => println!("pointer leave"),
        wl_pointer::Event::Button {
            state: WEnum::Value(state),
            serial,
            ..
        } => {
            if state == wl_pointer::ButtonState::Pressed {
                client.press = serial;
                println!("pointer press");
            } else {
                println!("pointer release");
            }
        }
        _ => {}
    }
});
fn name(action: DndAction) -> String {
    let names = [
        (DndAction::Copy, "copy"),
        (DndAction::Move, "move"),
        (DndAction::Ask, "ask"),
    ];
    let names: Vec<_> = (names.iter().filter(|(a, _)| action.contains(*a)))
        .map(|(_, n)| *n)
        .collect();
    if names.is_empty() {
        "none".into()
    } else {
        names.join("+")
    }
}
fn known(action: WEnum<DndAction>) -> String {
    action.into_result().map_or("unknown".into(), name)
}
events!(Offer, (), |_, _, event| {
    match event {
        offer::Event::Offer { mime_type } => println!("offer type {mime_type}"),
        offer::Event::SourceActions { source_actions } => {
            println!("offer can {}", known(source_actions));
        }
        offer::Event::Action { dnd_action } => println!("offer action {}", known(dnd_action)),
        _ => {}
    }
});
events!(Source, (), |_, _, event| {
    match event {
        source::Event::Target { mime_type } => {
            println!("source target {}", mime_type.as_deref().unwrap_or("none"));
        }
        source::Event::Send { fd, .. } => {
            println!("source send");
            let _ = std::fs::File::from(fd).write_all(b"dragged");
        }
        source::Event::Cancelled => println!("source cancelled"),
        source::Event::DndDropPerformed => println!("source dropped"),
        source::Event::DndFinished => println!("source finished"),
        source::Event::Action { dnd_action } => println!("source action {}", known(dnd_action)),
        _ => {}
    }
});
impl Dispatch<Device, ()> for Client {
    fn event(
        client: &mut Self,
        _: &Device,
        event: device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            device::Event::Enter {
                serial, x, y, id, ..
            } => {
                let what = if id.is_some() { "with" } else { "without" };
                println!("drag enter {x} {y} {what}");
                client.enter = serial;
                client.offer = id;
                if let (Some((wanted, preferred)), Some(offer)) = (client.auto, &client.offer) {
                    offer.accept(serial, Some(TEXT.into()));
                    offer.set_actions(wanted, preferred);
                }
            }
            device::Event::Motion { x, y, .. } => println!("drag motion {x} {y}"),
            // Keep the offer, as an app that is late.
            device::Event::Leave => println!("drag leave"),
            device::Event::Drop => println!("drag drop"),
            _ => {}
        }
    }
    event_created_child!(Client, Device, [device::EVT_DATA_OFFER_OPCODE => (Offer, ())]);
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let color = u32::from_str_radix(&args.next().ok_or("needs a color")?, 16)?;
    let version: u32 = args.next().ok_or("needs a version")?.parse()?;
    let conn = connection::private_connection()?;
    let (globals, mut queue): (_, EventQueue<Client>) = registry_queue_init(&conn)?;
    let qh = queue.handle();
    let compositor: WlCompositor = globals.bind(&qh, 4..=4, ())?;
    let base: XdgWmBase = globals.bind(&qh, 1..=1, ())?;
    let shm: WlShm = globals.bind(&qh, 1..=1, ())?;
    let seat: WlSeat = globals.bind(&qh, 1..=1, ())?;
    let manager: Manager = globals.bind(&qh, version..=version, ())?;
    let device = manager.get_data_device(&seat, &qh, ());
    let _keyboard = seat.get_keyboard(&qh, ());
    let _pointer = seat.get_pointer(&qh, ());
    let surface = compositor.create_surface(&qh, ());
    let xdg = base.get_xdg_surface(&surface, &qh, ());
    let _top = xdg.get_toplevel(&qh, ());
    surface.commit();
    let mut client = Client::default();
    let (mut source, mut icon): (Option<Source>, Option<WlSurface>) = (None, None);
    let (send, commands) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                return;
            }
        }
    });
    let actions = |bits: &str| -> Result<DndAction, Box<dyn Error>> {
        Ok(DndAction::from_bits_retain(bits.parse()?))
    };
    loop {
        // A fixture may poll. The host under test may not.
        if let Err(error) = queue.roundtrip(&mut client) {
            println!("error {:?}", conn.protocol_error().ok_or(error)?);
            return Ok(());
        }
        if std::mem::take(&mut client.paint) {
            buffer::paint(&shm, &surface, 300, 200, color, &qh);
            println!("painted");
        }
        let line = match commands.recv_timeout(Duration::from_millis(10)) {
            Ok(line) => line,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
        };
        let offer = client.offer.clone();
        let offer = || offer.clone().ok_or("no offer");
        let words: Vec<_> = line.split(' ').collect();
        match words[..] {
            ["source", bits] => {
                let new = manager.create_data_source(&qh, ());
                new.offer(TEXT.into());
                new.offer("text/other".into());
                if bits != "old" {
                    new.set_actions(actions(bits)?);
                }
                source = Some(new);
            }
            ["late"] => source
                .as_ref()
                .ok_or("no source")?
                .offer("text/late".into()),
            // The size of the picture, and the color.
            ["icon", w, h, rgb] => {
                let new = compositor.create_surface(&qh, ());
                new.frame(&qh, ());
                let size = (w.parse()?, h.parse()?);
                buffer::paint_at(&shm, &new, size, (0, 0), u32::from_str_radix(rgb, 16)?, &qh);
                icon = Some(new);
            }
            ["shift", x, y, w, h, rgb] => {
                let icon = icon.as_ref().ok_or("no icon")?;
                icon.frame(&qh, ());
                let size = (w.parse()?, h.parse()?);
                let by = (x.parse()?, y.parse()?);
                buffer::paint_at(&shm, icon, size, by, u32::from_str_radix(rgb, 16)?, &qh);
            }
            ["drag"] => {
                device.start_drag(source.as_ref(), &surface, icon.as_ref(), client.press);
            }
            // The keyboard focus that the press has brought.
            ["drag-focus"] => {
                device.start_drag(source.as_ref(), &surface, None, client.focus);
            }
            // Not the press that is held.
            ["drag-stale"] => {
                device.start_drag(source.as_ref(), &surface, None, client.press - 1);
            }
            ["drag-window"] => {
                device.start_drag(None, &surface, Some(&surface), client.press);
            }
            ["select"] => device.set_selection(source.as_ref(), client.press),
            ["source-again", bits] => {
                source
                    .as_ref()
                    .ok_or("no source")?
                    .set_actions(actions(bits)?);
            }
            ["auto", wanted, preferred] => {
                client.auto = Some((actions(wanted)?, actions(preferred)?));
            }
            ["manual"] => client.auto = None,
            ["accept", mime] => {
                let mime = (mime != "none").then(|| mime.to_owned());
                offer()?.accept(client.enter, mime);
            }
            ["want", wanted, preferred] => {
                offer()?.set_actions(actions(wanted)?, actions(preferred)?);
            }
            ["read"] => {
                let (mut read, write) = std::io::pipe()?;
                offer()?.receive(TEXT.into(), write.as_fd());
                drop(write);
                queue.roundtrip(&mut client)?;
                let (send, done) = mpsc::channel();
                std::thread::spawn(move || {
                    let mut text = String::new();
                    let _ = read.read_to_string(&mut text);
                    let _ = send.send(text);
                });
                // The source can be this app.
                let text = loop {
                    if let Ok(text) = done.recv_timeout(Duration::from_millis(5)) {
                        break text;
                    }
                    queue.roundtrip(&mut client)?;
                };
                println!("read [{text}]");
            }
            ["finish"] => offer()?.finish(),
            ["drop-offer"] => {
                offer()?.destroy();
                client.offer = None;
            }
            ["drop-source"] => source.take().ok_or("no source")?.destroy(),
            ["drop-icon"] => icon.take().ok_or("no icon")?.destroy(),
            // Everything sent so far has arrived.
            ["sync"] => {}
            ["no-icon"] => icon = None,
            ["no-source"] => source = None,
            _ => return Err("unknown command".into()),
        }
        if let Err(error) = queue.roundtrip(&mut client) {
            println!("error {:?}", conn.protocol_error().ok_or(error)?);
            return Ok(());
        }
        println!("done");
    }
}
