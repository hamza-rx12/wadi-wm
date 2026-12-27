//! Exercise layer reservations and lock notifications on the test display.
//! This is a protocol fixture, never use it to secure a desktop.
#[path = "test-buffer.rs"]
mod buffer;
#[path = "test-connection.rs"]
mod connection;
use std::{error::Error, io};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer, wl_compositor::WlCompositor, wl_keyboard, wl_output::WlOutput,
        wl_registry, wl_seat::WlSeat, wl_shm::WlShm, wl_shm_pool::WlShmPool,
        wl_subcompositor::WlSubcompositor, wl_subsurface::WlSubsurface, wl_surface::WlSurface,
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
        if let wl_keyboard::Event::Enter { ref surface, .. } = event {
            println!("focus {}", surface.id().protocol_id());
        }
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
delegate_noop!(Client:WlSubcompositor);
delegate_noop!(Client:WlSubsurface);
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

impl Dispatch<LockSurface, (WlSurface, u32)> for Client {
    fn event(
        state: &mut Self,
        proxy: &LockSurface,
        event: ext_session_lock_surface_v1::Event,
        (surface, color): &(WlSurface, u32),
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
                if state.interactive { *color } else { 0 },
                qh,
            );
        }
    }
}

impl Dispatch<Panel, (WlSurface, u32)> for Client {
    fn event(
        state: &mut Self,
        proxy: &Panel,
        event: zwlr_layer_surface_v1::Event,
        (surface, color): &(WlSurface, u32),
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
                    if state.interactive { *color } else { 0 },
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
    let interactive = client.interactive;
    let add = |lock: &Lock, output: &WlOutput, color: u32| {
        let surface = compositor.create_surface(&qh, ());
        if interactive {
            println!("cover {color:x} {}", surface.id().protocol_id());
        }
        let role = lock.get_lock_surface(&surface, output, &qh, (surface.clone(), color));
        (role, surface)
    };
    let outputs = || {
        globals
            .contents()
            .clone_list()
            .into_iter()
            .filter(|g| g.interface == "wl_output")
            .map(|g| {
                globals
                    .registry()
                    .bind::<WlOutput, _, _>(g.name, 1, &qh, ())
            })
            .collect::<Vec<_>>()
    };
    let mut covers = Vec::new();
    let mut first = None;
    let mut retired = None;
    let mut part = None;
    let mut panel = None;
    match std::env::args().nth(1).as_deref() {
        Some("lock") => {
            let manager: LockManager = globals.bind(&qh, 1..=1, ())?;
            let object = manager.lock(&qh, ());
            if !client.interactive {
                covers.extend(outputs().iter().map(|output| add(&object, output, 0)));
            }
            // Some programs draw before they hear that the screen is locked.
            if std::env::args().nth(3).as_deref() == Some("early") {
                covers.extend(
                    outputs()
                        .iter()
                        .map(|output| add(&object, output, 0x8721ad)),
                );
            }
            lock = Some(object);
        }
        Some(role @ ("panel" | "wallpaper")) => {
            let wallpaper = role == "wallpaper";
            let shell: Shell = globals.bind(&qh, 1..=4, ())?;
            let surface = compositor.create_surface(&qh, ());
            let object = shell.get_layer_surface(
                &surface,
                None,
                if wallpaper {
                    Layer::Background
                } else {
                    Layer::Top
                },
                "wadi-test".into(),
                &qh,
                (surface.clone(), 0xca5e18),
            );
            if wallpaper {
                object.set_anchor(Anchor::all());
                object.set_exclusive_zone(-1);
            } else {
                object.set_size(0, 48);
                object.set_anchor(Anchor::Left | Anchor::Right | Anchor::Top);
                object.set_exclusive_zone(48);
                object.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
            }
            surface.commit();
            // Another color covers this many units at the right.
            if let Some(width) = std::env::args().nth(3) {
                let half = compositor.create_surface(&qh, ());
                let object = shell.get_layer_surface(
                    &half,
                    None,
                    Layer::Background,
                    "wadi-test".into(),
                    &qh,
                    (half.clone(), 0x1890ca),
                );
                object.set_size(width.parse()?, 0);
                object.set_anchor(Anchor::Right | Anchor::Top | Anchor::Bottom);
                object.set_exclusive_zone(-1);
                half.commit();
            }
            panel = Some((object, surface));
        }
        _ => return Err("expected lock, panel or wallpaper".into()),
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
        if let Some(lock) = &lock {
            match line.trim() {
                "show" => covers.extend(outputs().iter().map(|output| add(lock, output, 0x8721ad))),
                "pair" => {
                    let heads = outputs();
                    for (head, color) in heads.iter().zip([0x8721ad, 0x158561]) {
                        covers.push(add(lock, head, color));
                    }
                    first = heads.into_iter().next();
                }
                "drop-first" => {
                    let (role, root) = covers.remove(0);
                    role.destroy();
                    retired = Some(root);
                }
                "replace" => {
                    covers.push(add(lock, first.as_ref().ok_or("no first head")?, 0x8721ad))
                }
                "release-root" => retired.take().ok_or("no retired root")?.destroy(),
                "invalid-serial" => covers[0].0.ack_configure(0),
                "wrong-size" => buffer::paint(&client.shm, &covers[0].1, 20, 20, 0, &qh),
                "duplicate" => {
                    add(lock, &outputs()[0], 0x8721ad);
                }
                // A part of the cover that changes without a commit of the cover.
                "part" => {
                    let sub: WlSubcompositor = globals.bind(&qh, 1..=1, ())?;
                    let surface = compositor.create_surface(&qh, ());
                    let role = sub.get_subsurface(&surface, &covers[0].1, &qh, ());
                    role.set_desync();
                    buffer::paint(&client.shm, &surface, 40, 40, 0x2266aa, &qh);
                    covers[0].1.commit();
                    part = Some((role, surface));
                }
                "tint" => {
                    let (_, surface) = part.as_ref().ok_or("no part")?;
                    buffer::paint(&client.shm, surface, 40, 40, 0xca5e18, &qh);
                }
                "null" => {
                    covers[0].1.attach(None, 0, 0);
                    covers[0].1.commit();
                }
                "clear" => {
                    for (role, root) in covers.drain(..) {
                        role.destroy();
                        root.destroy();
                    }
                }
                _ => {}
            }
        }
        if let Some((panel, surface)) = &panel {
            match line.trim() {
                "resize" => {
                    panel.set_size(0, 64);
                    panel.set_exclusive_zone(64);
                    panel.set_margin(4, 0, 0, 0);
                }
                "overlay" => panel.set_layer(Layer::Overlay),
                "top" => panel.set_layer(Layer::Top),
                "exclusive" => panel.set_keyboard_interactivity(KeyboardInteractivity::Exclusive),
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
