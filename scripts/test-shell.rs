//! Exercise layer reservations and lock notifications on the test display.
//! This is a protocol fixture, never use it to secure a desktop.
#[path = "test-buffer.rs"]
mod buffer;
#[path = "test-connection.rs"]
mod connection;
use std::{error::Error, io};
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer, wl_compositor::WlCompositor, wl_keyboard, wl_output::WlOutput,
        wl_registry, wl_seat::WlSeat, wl_shm::WlShm, wl_shm_pool::WlShmPool, wl_surface::WlSurface,
    },
};
use wayland_protocols::ext::session_lock::v1::client::{
    ext_session_lock_manager_v1::ExtSessionLockManagerV1 as LockManager,
    ext_session_lock_surface_v1::{self, ExtSessionLockSurfaceV1 as LockSurface},
    ext_session_lock_v1::{self, ExtSessionLockV1 as Lock},
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1 as Shell},
    zwlr_layer_surface_v1::{self, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1 as Panel},
};

struct Client {
    shm: WlShm,
    ready: bool,
    interactive: bool,
}

delegate_noop!(Client:ignore WlSeat);
impl Dispatch<wl_keyboard::WlKeyboard, ()> for Client {
    fn event(
        _: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Key {
            key,
            state: WEnum::Value(wl_keyboard::KeyState::Pressed),
            ..
        } = event
        {
            println!("key {key}");
        }
    }
}
delegate_noop!(Client:ignore WlOutput);
delegate_noop!(Client:ignore WlSurface);
delegate_noop!(Client:ignore WlBuffer);
delegate_noop!(Client:ignore WlShm);
delegate_noop!(Client:WlShmPool);
delegate_noop!(Client:WlCompositor);
delegate_noop!(Client:Shell);
delegate_noop!(Client:LockManager);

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

impl Dispatch<Lock, ()> for Client {
    fn event(
        state: &mut Self,
        _: &Lock,
        event: ext_session_lock_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_session_lock_v1::Event::Locked => state.ready = true,
            _ => panic!("unexpected lock event {event:?}"),
        }
    }
}

impl Dispatch<LockSurface, WlSurface> for Client {
    fn event(
        state: &mut Self,
        proxy: &LockSurface,
        event: ext_session_lock_surface_v1::Event,
        surface: &WlSurface,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let ext_session_lock_surface_v1::Event::Configure {
            serial,
            width,
            height,
        } = event
        {
            proxy.ack_configure(serial);
            buffer::paint(
                &state.shm,
                surface,
                width,
                height,
                if state.interactive { 0x8721ad } else { 0 },
                qh,
            );
        }
    }
}

impl Dispatch<Panel, WlSurface> for Client {
    fn event(
        state: &mut Self,
        proxy: &Panel,
        event: zwlr_layer_surface_v1::Event,
        surface: &WlSurface,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                proxy.ack_configure(serial);
                buffer::paint(
                    &state.shm,
                    surface,
                    width,
                    height,
                    if state.interactive { 0xca5e18 } else { 0 },
                    qh,
                );
                state.ready = true;
            }
            _ => panic!("unexpected panel event {event:?}"),
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let conn = connection::private_connection()?;
    let (globals, mut queue) = registry_queue_init::<Client>(&conn)?;
    let qh = queue.handle();
    let compositor: WlCompositor = globals.bind(&qh, 1..=4, ())?;
    let mut client = Client {
        shm: globals.bind(&qh, 1..=1, ())?,
        ready: false,
        interactive: std::env::args().nth(2).as_deref() == Some("probe"),
    };
    let mut lock = None;
    if client.interactive {
        let seat: WlSeat = globals.bind(&qh, 1..=5, ())?;
        seat.get_keyboard(&qh, ());
    }
    let add_surfaces = |object: &Lock| {
        for global in globals.contents().clone_list() {
            if global.interface == "wl_output" {
                let output: WlOutput = globals.registry().bind(global.name, 1, &qh, ());
                let surface = compositor.create_surface(&qh, ());
                object.get_lock_surface(&surface, &output, &qh, surface.clone());
            }
        }
    };
    let mut panel = None;
    match std::env::args().nth(1).as_deref() {
        Some("lock") => {
            let manager: LockManager = globals.bind(&qh, 1..=1, ())?;
            let object = manager.lock(&qh, ());
            if !client.interactive {
                add_surfaces(&object);
            }
            lock = Some(object);
        }
        Some("panel") => {
            let shell: Shell = globals.bind(&qh, 1..=4, ())?;
            let surface = compositor.create_surface(&qh, ());
            let object = shell.get_layer_surface(
                &surface,
                None,
                Layer::Top,
                "wadi-test".into(),
                &qh,
                surface.clone(),
            );
            object.set_size(0, 48);
            object.set_anchor(Anchor::Left | Anchor::Right | Anchor::Top);
            object.set_exclusive_zone(48);
            object.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
            surface.commit();
            panel = Some((object, surface));
        }
        _ => return Err("expected lock or panel".into()),
    }
    while !client.ready {
        queue.blocking_dispatch(&mut client)?;
    }
    queue.roundtrip(&mut client)?;
    println!("ready");
    loop {
        let mut line = String::new();
        if io::stdin().read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        if line.trim() == "show"
            && let Some(lock) = &lock
        {
            add_surfaces(lock);
        }
        if let Some((panel, surface)) = &panel {
            match line.trim() {
                "resize" => {
                    panel.set_size(0, 64);
                    panel.set_exclusive_zone(64);
                    panel.set_margin(4, 0, 0, 0);
                }
                "none" => panel.set_keyboard_interactivity(KeyboardInteractivity::None),
                "demand" => panel.set_keyboard_interactivity(KeyboardInteractivity::OnDemand),
                _ => {}
            }
            surface.commit();
        }
        queue.roundtrip(&mut client)?;
        queue.roundtrip(&mut client)?;
        println!("processed");
    }
    if let Some(lock) = lock {
        lock.unlock_and_destroy();
    }
    if let Some((panel, _)) = panel {
        panel.destroy();
    }
    queue.roundtrip(&mut client)?;
    Ok(())
}
