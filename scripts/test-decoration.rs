//! One window that negotiates its title bar on the private compositor. Each
//! stdin line is a command. Every answer is printed before the next frame.
#[path = "test-buffer.rs"]
mod buffer;
#[path = "test-connection.rs"]
mod connection;
use std::{error::Error, io::BufRead, sync::mpsc, time::Duration};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer, wl_compositor::WlCompositor, wl_registry, wl_shm::WlShm,
        wl_shm_pool::WlShmPool, wl_surface::WlSurface,
    },
};
use wayland_protocols::xdg::{
    decoration::zv1::client::{
        zxdg_decoration_manager_v1::ZxdgDecorationManagerV1 as Manager,
        zxdg_toplevel_decoration_v1::{self as decoration, Mode, ZxdgToplevelDecorationV1},
    },
    shell::client::{
        xdg_surface::{self, XdgSurface},
        xdg_toplevel::{self, XdgToplevel},
        xdg_wm_base::{self, XdgWmBase},
    },
};
use wayland_protocols_misc::server_decoration::client::org_kde_kwin_server_decoration_manager::{
    self as kde, OrgKdeKwinServerDecorationManager as Kde,
};

#[derive(Default)]
struct Client {
    configures: u32,
    mapped: bool,
    paint: bool,
}
delegate_noop!(Client: WlCompositor);
delegate_noop!(Client: Manager);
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
events!(XdgToplevel, (), |_, _, event| {
    if let xdg_toplevel::Event::Close = event {
        println!("close");
    }
});
events!(XdgWmBase, (), |_, base, event| {
    if let xdg_wm_base::Event::Ping { serial } = event {
        base.pong(serial);
    }
});
events!(XdgSurface, (), |client, xdg, event| {
    if let xdg_surface::Event::Configure { serial } = event {
        xdg.ack_configure(serial);
        client.configures += 1;
        client.paint = client.mapped;
        println!("configure {}", client.configures);
    }
});
events!(ZxdgToplevelDecorationV1, (), |_, _, event| {
    if let decoration::Event::Configure {
        mode: WEnum::Value(mode),
    } = event
    {
        println!("mode {mode:?}");
    }
});
events!(Kde, (), |_, _, event| {
    if let kde::Event::DefaultMode { mode } = event {
        println!("kde {}", u32::from(mode));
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
    let _kde: Kde = globals.bind(&qh, 1..=1, ())?;
    let surface = compositor.create_surface(&qh, ());
    let xdg = base.get_xdg_surface(&surface, &qh, ());
    let top = xdg.get_toplevel(&qh, ());
    let mut bar = manager.get_toplevel_decoration(&top, &qh, ());
    surface.commit();
    let mut client = Client {
        mapped: true,
        ..Client::default()
    };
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
            Ok(line) => match line.as_str() {
                "client" => bar.set_mode(Mode::ClientSide),
                "server" => bar.set_mode(Mode::ServerSide),
                "unset" => bar.unset_mode(),
                "again" => {
                    bar.destroy();
                    bar = manager.get_toplevel_decoration(&top, &qh, ());
                }
                "unmap" => {
                    client.mapped = false;
                    surface.attach(None, 0, 0);
                    surface.commit();
                }
                "map" => {
                    client.mapped = true;
                    surface.commit();
                }
                _ => return Err("unknown command".into()),
            },
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}
