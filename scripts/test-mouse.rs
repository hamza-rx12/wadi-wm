//! One window that captures the mouse as a game does, on the private
//! compositor. Each stdin line is a command. It prints what the pointer and
//! the captures report.
#[path = "test-buffer.rs"]
mod buffer;
#[path = "test-connection.rs"]
mod connection;
use std::{error::Error, io::BufRead, sync::mpsc, time::Duration};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_keyboard::{self, WlKeyboard},
        wl_pointer::{self, WlPointer},
        wl_region::WlRegion,
        wl_registry,
        wl_seat::WlSeat,
        wl_shm::WlShm,
        wl_shm_pool::WlShmPool,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::wp::{
    pointer_constraints::zv1::client::{
        zwp_confined_pointer_v1::{self as confined, ZwpConfinedPointerV1 as Confined},
        zwp_locked_pointer_v1::{self as locked, ZwpLockedPointerV1 as Locked},
        zwp_pointer_constraints_v1::{Lifetime, ZwpPointerConstraintsV1 as Constraints},
    },
    relative_pointer::zv1::client::{
        zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1 as Relatives,
        zwp_relative_pointer_v1::{self as relative, ZwpRelativePointerV1 as Relative},
    },
};
use wayland_protocols::xdg::shell::client::{
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::XdgToplevel,
    xdg_wm_base::{self, XdgWmBase},
};
#[derive(Default)]
struct Client {
    paint: bool,
    still: bool,
}
delegate_noop!(Client: WlCompositor);
delegate_noop!(Client: Constraints);
delegate_noop!(Client: Relatives);
delegate_noop!(Client: ignore WlRegion);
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
events!(WlKeyboard, (), |_, _, event| {
    match event {
        wl_keyboard::Event::Enter { .. } => println!("focus"),
        wl_keyboard::Event::Leave { .. } => println!("blur"),
        _ => {}
    }
});
events!(WlPointer, (), |_, _, event| {
    match event {
        wl_pointer::Event::Enter {
            surface_x,
            surface_y,
            ..
        } => println!("enter {surface_x} {surface_y}"),
        wl_pointer::Event::Motion {
            surface_x,
            surface_y,
            ..
        } => println!("motion {surface_x} {surface_y}"),
        wl_pointer::Event::Leave { .. } => println!("leave"),
        wl_pointer::Event::Button {
            state: WEnum::Value(wl_pointer::ButtonState::Pressed),
            ..
        } => println!("press"),
        _ => {}
    }
});
events!(Relative, (), |_, _, event| {
    if let relative::Event::RelativeMotion {
        dx,
        dy,
        dx_unaccel,
        dy_unaccel,
        ..
    } = event
    {
        println!("raw {dx} {dy} {dx_unaccel} {dy_unaccel}");
    }
});
events!(Locked, (), |_, _, event| {
    match event {
        locked::Event::Locked => println!("held"),
        locked::Event::Unlocked => println!("freed"),
        _ => {}
    }
});
events!(Confined, (), |_, _, event| {
    match event {
        confined::Event::Confined => println!("held"),
        confined::Event::Unconfined => println!("freed"),
        _ => {}
    }
});

fn main() -> Result<(), Box<dyn Error>> {
    let conn = connection::private_connection()?;
    let (globals, mut queue): (_, EventQueue<Client>) = registry_queue_init(&conn)?;
    let qh = queue.handle();
    let compositor: WlCompositor = globals.bind(&qh, 4..=4, ())?;
    let base: XdgWmBase = globals.bind(&qh, 1..=1, ())?;
    let shm: WlShm = globals.bind(&qh, 1..=1, ())?;
    let constraints: Constraints = globals.bind(&qh, 1..=1, ())?;
    let relatives: Relatives = globals.bind(&qh, 1..=1, ())?;
    let seat: WlSeat = globals.bind(&qh, 1..=1, ())?;
    let _keyboard = seat.get_keyboard(&qh, ());
    let pointer = seat.get_pointer(&qh, ());
    let _relative = relatives.get_relative_pointer(&pointer, &qh, ());
    let surface = compositor.create_surface(&qh, ());
    let xdg = base.get_xdg_surface(&surface, &qh, ());
    let _top = xdg.get_toplevel(&qh, ());
    surface.commit();
    let mut client = Client::default();
    let (mut lock, mut confine): (Option<Locked>, Option<Confined>) = (None, None);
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
        if !client.still && std::mem::take(&mut client.paint) {
            buffer::paint(&shm, &surface, 320, 240, 0x2266aa, &qh);
            println!("painted");
        }
        match commands.recv_timeout(Duration::from_millis(20)) {
            Ok(line) => {
                let words: Vec<_> = line.split(' ').collect();
                match words[..] {
                    ["lock"] => {
                        lock = Some(constraints.lock_pointer(
                            &surface,
                            &pointer,
                            None,
                            Lifetime::Persistent,
                            &qh,
                            (),
                        ));
                    }
                    ["lock-once"] => {
                        lock = Some(constraints.lock_pointer(
                            &surface,
                            &pointer,
                            None,
                            Lifetime::Oneshot,
                            &qh,
                            (),
                        ));
                    }
                    ["confine"] => {
                        confine = Some(constraints.confine_pointer(
                            &surface,
                            &pointer,
                            None,
                            Lifetime::Persistent,
                            &qh,
                            (),
                        ));
                    }
                    // Only this part of the window, from the next commit on.
                    ["region", x, y, w, h] => {
                        let region = compositor.create_region(&qh, ());
                        region.add(x.parse()?, y.parse()?, w.parse()?, h.parse()?);
                        if let Some(confine) = &confine {
                            confine.set_region(Some(&region));
                        }
                        surface.commit();
                    }
                    ["hint", x, y] => {
                        if let Some(lock) = &lock {
                            lock.set_cursor_position_hint(x.parse()?, y.parse()?);
                        }
                        surface.commit();
                    }
                    // Answer no configure, as an app that is busy.
                    ["still"] => client.still = true,
                    ["paint"] => client.still = false,
                    ["free"] => {
                        if let Some(lock) = lock.take() {
                            lock.destroy();
                        }
                        if let Some(confine) = confine.take() {
                            confine.destroy();
                        }
                    }
                    _ => return Err("unknown command".into()),
                }
                queue.roundtrip(&mut client)?;
                println!("done");
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}
