//! A client that draws at the scale it is told. Each pixel stores its own
//! position, so a capture shows any resampling, shift or missing line.
#[path = "test-connection.rs"]
mod connection;
use std::{collections::HashMap, error::Error, io::Write, os::fd::AsFd};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_pointer::{self, WlPointer},
        wl_registry,
        wl_seat::WlSeat,
        wl_shm::{Format, WlShm},
        wl_shm_pool::WlShmPool,
        wl_subcompositor::WlSubcompositor,
        wl_subsurface::WlSubsurface,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::{
    wp::{
        fractional_scale::v1::client::{
            wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1 as Manager,
            wp_fractional_scale_v1::{self as fractional, WpFractionalScaleV1 as Fractional},
        },
        viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
    },
    xdg::shell::client::{
        xdg_popup::{self, XdgPopup},
        xdg_positioner::{Anchor, Gravity, XdgPositioner},
        xdg_surface::{self, XdgSurface},
        xdg_toplevel::{self, XdgToplevel},
        xdg_wm_base::{self, XdgWmBase},
    },
};

/// An invisible border around the window, as client-side shadows have.
const SHADOW: (i32, i32) = (7, 5);

struct Pane {
    name: &'static str,
    surface: WlSurface,
    viewport: WpViewport,
    size: (i32, i32),
    shadow: (i32, i32),
    configured: bool,
    scale: u32,
    painted: Option<((i32, i32), u32)>,
}

struct Client {
    shm: WlShm,
    panes: Vec<Pane>,
    under: Option<usize>,
    buffers: HashMap<(u32, u32, usize), WlBuffer>,
}

impl Client {
    fn paint(&mut self, index: usize, qh: &QueueHandle<Self>) {
        let pane = &mut self.panes[index];
        // A compositor without the first scale event would be a failure.
        if !pane.configured || pane.scale == 0 || pane.painted == Some((pane.size, pane.scale)) {
            return;
        }
        let whole = (
            pane.size.0 + 2 * pane.shadow.0,
            pane.size.1 + 2 * pane.shadow.1,
        );
        let pixels = |length: i32| (length as u32 * pane.scale * 2 + 120) / 240;
        let (w, h) = (pixels(whole.0), pixels(whole.1));
        let shm = &self.shm;
        let buffer = self.buffers.entry((w, h, index)).or_insert_with(|| {
            let mut bytes = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h {
                for x in 0..w {
                    let high = (x >> 8) | (y >> 8) << 3 | (index as u32) << 6;
                    let rgb = (x & 255) << 16 | (y & 255) << 8 | high;
                    bytes.extend(rgb.to_ne_bytes());
                }
            }
            let flags = rustix::fs::MemfdFlags::CLOEXEC;
            let mut file = std::fs::File::from(rustix::fs::memfd_create("scale", flags).unwrap());
            file.write_all(&bytes).unwrap();
            let pool = shm.create_pool(file.as_fd(), bytes.len() as i32, qh, ());
            let format = Format::Xrgb8888;
            let buffer = pool.create_buffer(0, w as i32, h as i32, 4 * w as i32, format, qh, ());
            pool.destroy();
            buffer
        });
        pane.surface.attach(Some(buffer), 0, 0);
        pane.surface.damage(0, 0, whole.0, whole.1);
        pane.viewport.set_destination(whole.0, whole.1);
        pane.surface.commit();
        pane.painted = Some((pane.size, pane.scale));
        println!(
            "{} painted {w} {h} at {} for {} {}",
            pane.name, pane.scale, pane.size.0, pane.size.1
        );
    }
}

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
impl Dispatch<Fractional, usize> for Client {
    fn event(
        state: &mut Self,
        _: &Fractional,
        event: fractional::Event,
        index: &usize,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let fractional::Event::PreferredScale { scale } = event {
            let pane = &mut state.panes[*index];
            println!("{} scale {scale}", pane.name);
            pane.scale = scale;
            state.paint(*index, qh);
        }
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
impl Dispatch<XdgSurface, usize> for Client {
    fn event(
        state: &mut Self,
        surface: &XdgSurface,
        event: xdg_surface::Event,
        index: &usize,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
            let pane = &mut state.panes[*index];
            pane.configured = true;
            surface.set_window_geometry(pane.shadow.0, pane.shadow.1, pane.size.0, pane.size.1);
            state.paint(*index, qh);
        }
    }
}
impl Dispatch<XdgToplevel, ()> for Client {
    fn event(
        state: &mut Self,
        _: &XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_toplevel::Event::Configure { width, height, .. } = event
            && width > 0
        {
            state.panes[0].size = (width, height);
        }
    }
}
impl Dispatch<XdgPopup, ()> for Client {
    fn event(
        _: &mut Self,
        _: &XdgPopup,
        event: xdg_popup::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_popup::Event::PopupDone = event {
            println!("popup dismissed");
        }
    }
}
impl Dispatch<WlPointer, ()> for Client {
    fn event(
        state: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let (x, y) = match event {
            wl_pointer::Event::Enter {
                surface,
                surface_x,
                surface_y,
                ..
            } => {
                state.under = state.panes.iter().position(|p| p.surface == surface);
                (surface_x, surface_y)
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => (surface_x, surface_y),
            wl_pointer::Event::Leave { .. } => {
                state.under = None;
                println!("leave");
                return;
            }
            _ => return,
        };
        if let Some(index) = state.under {
            println!("{} at {x} {y}", state.panes[index].name);
        }
    }
}
delegate_noop!(Client: WlCompositor);
delegate_noop!(Client: ignore WlSurface);
delegate_noop!(Client: ignore WlShm);
delegate_noop!(Client: ignore WlSeat);
delegate_noop!(Client: ignore WlBuffer);
delegate_noop!(Client: WlShmPool);
delegate_noop!(Client: Manager);
delegate_noop!(Client: WpViewporter);
delegate_noop!(Client: WlSubcompositor);
delegate_noop!(Client: WlSubsurface);
delegate_noop!(Client: WpViewport);
delegate_noop!(Client: XdgPositioner);

fn main() -> Result<(), Box<dyn Error>> {
    let flag = |name| std::env::args().any(|arg| arg == name);
    let conn = connection::private_connection()?;
    let (globals, mut queue) = registry_queue_init::<Client>(&conn)?;
    let qh = queue.handle();
    let compositor: WlCompositor = globals.bind(&qh, 1..=4, ())?;
    let manager: Manager = globals.bind(&qh, 1..=1, ())?;
    let viewporter: WpViewporter = globals.bind(&qh, 1..=1, ())?;
    let base: XdgWmBase = globals.bind(&qh, 1..=3, ())?;
    let seat: WlSeat = globals.bind(&qh, 1..=5, ())?;
    seat.get_pointer(&qh, ());
    let pane = |index, name, size, shadow| {
        let surface = compositor.create_surface(&qh, ());
        manager.get_fractional_scale(&surface, &qh, index);
        Pane {
            name,
            viewport: viewporter.get_viewport(&surface, &qh, ()),
            surface,
            size,
            shadow,
            configured: false,
            scale: 0,
            painted: None,
        }
    };
    let shadow = if flag("shadow") { SHADOW } else { (0, 0) };
    let window = pane(0, "window", (320, 240), shadow);
    let role = base.get_xdg_surface(&window.surface, &qh, 0);
    role.get_toplevel(&qh, ());
    window.surface.commit();
    let mut client = Client {
        shm: globals.bind(&qh, 1..=1, ())?,
        panes: vec![window],
        under: None,
        buffers: HashMap::new(),
    };
    while client.panes[0].painted.is_none() {
        queue.blocking_dispatch(&mut client)?;
    }
    if flag("cover") {
        // One opaque blue pixel, stretched over any size the window can get.
        let cover = compositor.create_surface(&qh, ());
        let children: WlSubcompositor = globals.bind(&qh, 1..=1, ())?;
        let child = children.get_subsurface(&cover, &client.panes[0].surface, &qh, ());
        child.set_desync();
        let flags = rustix::fs::MemfdFlags::CLOEXEC;
        let mut file = std::fs::File::from(rustix::fs::memfd_create("cover", flags)?);
        file.write_all(&0x2266aa_u32.to_ne_bytes())?;
        let pool = client.shm.create_pool(file.as_fd(), 4, &qh, ());
        let buffer = pool.create_buffer(0, 1, 1, 4, Format::Xrgb8888, &qh, ());
        let (w, h) = (1280, 720);
        viewporter
            .get_viewport(&cover, &qh, ())
            .set_destination(w, h);
        cover.attach(Some(&buffer), 0, 0);
        cover.damage(0, 0, w, h);
        cover.commit();
        client.panes[0].surface.commit();
    }
    if flag("popup") {
        let popup = pane(1, "popup", (101, 53), (0, 0));
        let surface = popup.surface.clone();
        client.panes.push(popup);
        let positioner = base.create_positioner(&qh, ());
        positioner.set_size(101, 53);
        positioner.set_anchor_rect(33, 21, 1, 1);
        positioner.set_anchor(Anchor::BottomRight);
        positioner.set_gravity(Gravity::BottomRight);
        let child = base.get_xdg_surface(&surface, &qh, 1);
        child.get_popup(Some(&role), &positioner, &qh, ());
        surface.commit();
    }
    println!("ready {}", client.panes[0].surface.id().protocol_id());
    loop {
        queue.blocking_dispatch(&mut client)?;
    }
}
