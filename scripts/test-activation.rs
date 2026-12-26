//! One window that asks for activation tokens and uses them, on the private
//! compositor. Each stdin line is a command. It prints when it gains or loses
//! the keyboard.
#[path = "test-buffer.rs"]
mod buffer;
#[path = "test-connection.rs"]
mod connection;
use std::{
    error::Error,
    io::{BufRead, Write},
    sync::mpsc,
    time::Duration,
};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_keyboard::{self, WlKeyboard},
        wl_pointer::{self, WlPointer},
        wl_registry,
        wl_seat::WlSeat,
        wl_shm::WlShm,
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::wp::primary_selection::zv1::client::{
    zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1 as Selections,
    zwp_primary_selection_device_v1::{self as device, ZwpPrimarySelectionDeviceV1 as Device},
    zwp_primary_selection_offer_v1::ZwpPrimarySelectionOfferV1 as Offer,
    zwp_primary_selection_source_v1::{self as source, ZwpPrimarySelectionSourceV1 as Source},
};
use wayland_protocols::xdg::{
    activation::v1::client::{
        xdg_activation_token_v1::{self as token, XdgActivationTokenV1 as Token},
        xdg_activation_v1::XdgActivationV1 as Manager,
    },
    shell::client::{
        xdg_surface::{self, XdgSurface},
        xdg_toplevel::XdgToplevel,
        xdg_wm_base::{self, XdgWmBase},
    },
};
#[derive(Default)]
struct Client {
    serial: u32,
    press: u32,
    paint: bool,
}
delegate_noop!(Client: WlCompositor);
delegate_noop!(Client: Manager);
delegate_noop!(Client: ignore WlSeat);
delegate_noop!(Client: Selections);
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
    match event {
        wl_keyboard::Event::Enter { serial, .. } => {
            client.serial = serial;
            println!("focus");
        }
        wl_keyboard::Event::Leave { .. } => println!("blur"),
        wl_keyboard::Event::Key { serial, .. } => {
            client.serial = serial;
            println!("key");
        }
        _ => {}
    }
});
events!(WlPointer, (), |client, _, event| {
    if let wl_pointer::Event::Button {
        serial,
        state: WEnum::Value(wl_pointer::ButtonState::Pressed),
        ..
    } = event
    {
        client.press = serial;
        println!("press");
    }
});
events!(Source, (), |_, _, event| {
    if let source::Event::Send { fd, .. } = event {
        let _ = std::fs::File::from(fd).write_all(b"chosen");
    }
});
impl Dispatch<Device, ()> for Client {
    fn event(
        _: &mut Self,
        _: &Device,
        _: device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
    wayland_client::event_created_child!(Client, Device, [
        device::EVT_DATA_OFFER_OPCODE => (Offer, ()),
    ]);
}
delegate_noop!(Client: ignore Offer);
events!(Token, (), |_, proxy, event| {
    if let token::Event::Done { token } = event {
        println!("token {token}");
        proxy.destroy();
    }
});

fn main() -> Result<(), Box<dyn Error>> {
    let conn = connection::private_connection()?;
    let (globals, mut queue): (_, EventQueue<Client>) = registry_queue_init(&conn)?;
    let qh = queue.handle();
    let compositor: WlCompositor = globals.bind(&qh, 4..=4, ())?;
    let base: XdgWmBase = globals.bind(&qh, 1..=1, ())?;
    let shm: WlShm = globals.bind(&qh, 1..=1, ())?;
    let manager: Manager = globals.bind(&qh, 1..=1, ())?;
    let seat: WlSeat = globals.bind(&qh, 1..=1, ())?;
    let _keyboard = seat.get_keyboard(&qh, ());
    let _pointer = seat.get_pointer(&qh, ());
    let selections: Selections = globals.bind(&qh, 1..=1, ())?;
    let device = selections.get_device(&seat, &qh, ());
    let surface = compositor.create_surface(&qh, ());
    let xdg = base.get_xdg_surface(&surface, &qh, ());
    let _top = xdg.get_toplevel(&qh, ());
    surface.commit();
    let mut client = Client::default();
    let (send, commands) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                return;
            }
        }
    });
    loop {
        // A fixture may poll. The host under test may not.
        queue.roundtrip(&mut client)?;
        if std::mem::take(&mut client.paint) {
            buffer::paint(&shm, &surface, 320, 240, 0x2266aa, &qh);
            println!("painted");
        }
        match commands.recv_timeout(Duration::from_millis(20)) {
            Ok(line) => match line.split_once(' ') {
                Some(("activate", token)) => manager.activate(token.into(), &surface),
                // GTK selects text with the serial of the press.
                None if line == "select" => {
                    let source = selections.create_source(&qh, ());
                    source.offer("text/plain".into());
                    device.set_selection(Some(&source), client.press);
                }
                None => {
                    let token = manager.get_activation_token(&qh, ());
                    let serial = match line.as_str() {
                        "token" => client.serial,
                        "press" => client.press,
                        "forge" => client.serial.wrapping_add(1000),
                        _ => return Err("unknown command".into()),
                    };
                    token.set_serial(serial, &seat);
                    token.set_surface(&surface);
                    token.commit();
                }
                _ => return Err("unknown command".into()),
            },
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}
