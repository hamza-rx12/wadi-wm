//! Layer panels that change on command, to count what each change repaints.
//! Every command ends with "processed", after the host answered it.
#[path = "test-connection.rs"]
mod connection;
#[path = "test-bar-menu.rs"]
mod menu;
use std::{collections::BTreeMap, error::Error, io, io::Write, os::fd::AsFd};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer::{self, WlBuffer},
        wl_callback::{self, WlCallback},
        wl_compositor::WlCompositor,
        wl_output::WlOutput,
        wl_registry,
        wl_shm::{Format, WlShm},
        wl_shm_pool::WlShmPool,
        wl_subcompositor::WlSubcompositor,
        wl_subsurface::WlSubsurface,
        wl_surface::WlSurface,
    },
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1 as Shell},
    zwlr_layer_surface_v1::{
        self, Anchor, KeyboardInteractivity as Keys, ZwlrLayerSurfaceV1 as Role,
    },
};

type Patch = ([i32; 4], u32);

enum Kind {
    Panel(Role),
    Popup(menu::Popup),
}

/// A panel, or a popup that belongs to one.
struct Panel {
    kind: Kind,
    surface: WlSurface,
    size: (i32, i32),
    color: u32,
    patches: Vec<Patch>,
    child: Option<(WlSubsurface, WlSurface, (i32, i32))>,
}

struct Client {
    shm: WlShm,
    panels: BTreeMap<String, Panel>,
    frames: usize,
    input: Option<menu::Input>,
}

delegate_noop!(Client: ignore WlOutput);
delegate_noop!(Client: ignore WlSurface);
delegate_noop!(Client: ignore WlShm);
delegate_noop!(Client: WlShmPool);
delegate_noop!(Client: WlCompositor);
delegate_noop!(Client: WlSubcompositor);
delegate_noop!(Client: WlSubsurface);
delegate_noop!(Client: Shell);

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

impl Dispatch<WlBuffer, ()> for Client {
    fn event(
        _: &mut Self,
        buffer: &WlBuffer,
        event: wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            buffer.destroy();
        }
    }
}

impl Dispatch<WlCallback, ()> for Client {
    fn event(
        state: &mut Self,
        _: &WlCallback,
        event: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            state.frames += 1;
        }
    }
}

impl Dispatch<Role, String> for Client {
    fn event(
        state: &mut Self,
        role: &Role,
        event: zwlr_layer_surface_v1::Event,
        name: &String,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                role.ack_configure(serial);
                let size = (width as i32, height as i32);
                if let Some(panel) = state.panels.get_mut(name) {
                    panel.size = size;
                    panel.paint(&state.shm, [0, 0, size.0, size.1], qh);
                }
                println!("size {name} {width} {height}");
            }
            _ => println!("closed {name}"),
        }
    }
}

/// Colors have premultiplied alpha.
fn image(
    shm: &WlShm,
    (width, height): (i32, i32),
    color: u32,
    patches: &[Patch],
    qh: &QueueHandle<Client>,
) -> WlBuffer {
    let mut pixels = vec![color; (width * height) as usize];
    for ([x, y, w, h], color) in patches {
        for row in (*y).max(0)..(y + h).min(height) {
            let start = row * width;
            let ends = [*x, x + w].map(|x| start + x.clamp(0, width));
            pixels[ends[0] as usize..ends[1] as usize].fill(*color);
        }
    }
    let fd = rustix::fs::memfd_create("wadi-test", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
    let mut file = std::fs::File::from(fd);
    let bytes: Vec<u8> = pixels.iter().flat_map(|p| p.to_ne_bytes()).collect();
    file.write_all(&bytes).unwrap();
    let pool = shm.create_pool(file.as_fd(), bytes.len() as i32, qh, ());
    let buffer = pool.create_buffer(0, width, height, 4 * width, Format::Argb8888, qh, ());
    pool.destroy();
    buffer
}

impl Panel {
    fn role(&self) -> &Role {
        match &self.kind {
            Kind::Panel(role) => role,
            Kind::Popup(_) => panic!("a popup is no panel"),
        }
    }

    fn paint(&self, shm: &WlShm, [x, y, w, h]: [i32; 4], qh: &QueueHandle<Client>) {
        let buffer = image(shm, self.size, self.color, &self.patches, qh);
        self.surface.attach(Some(&buffer), 0, 0);
        self.surface.damage(x, y, w, h);
        self.surface.commit();
    }
}

fn layer(name: &str) -> Layer {
    match name {
        "background" => Layer::Background,
        "bottom" => Layer::Bottom,
        "top" => Layer::Top,
        "overlay" => Layer::Overlay,
        _ => panic!("unknown layer {name}"),
    }
}

fn anchor(edges: &str) -> Anchor {
    edges.chars().fold(Anchor::empty(), |all, edge| {
        all | match edge {
            't' => Anchor::Top,
            'b' => Anchor::Bottom,
            'l' => Anchor::Left,
            'r' => Anchor::Right,
            '-' => Anchor::empty(),
            _ => panic!("unknown edge {edge}"),
        }
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    let conn = connection::private_connection()?;
    let (globals, mut queue) = registry_queue_init::<Client>(&conn)?;
    let qh = queue.handle();
    let compositor: WlCompositor = globals.bind(&qh, 1..=4, ())?;
    let subcompositor: WlSubcompositor = globals.bind(&qh, 1..=1, ())?;
    let shell: Shell = globals.bind(&qh, 1..=4, ())?;
    let mut client = Client {
        shm: globals.bind(&qh, 1..=1, ())?,
        panels: BTreeMap::new(),
        frames: 0,
        input: None,
    };
    println!("ready");
    for line in io::stdin().lines() {
        let line = line?;
        let words: Vec<_> = line.split_whitespace().collect();
        let [command, name, args @ ..] = &words[..] else {
            break;
        };
        let number = |i: usize| args[i].parse::<i32>().unwrap();
        let color = |i: usize| u32::from_str_radix(args[i], 16).unwrap();
        if *command == "add" {
            // add NAME LAYER EDGES WIDTH HEIGHT ZONE COLOR [OUTPUT]
            let output = args.get(6).map(|index| {
                let all = globals.contents().clone_list();
                let mut outputs = all.iter().filter(|g| g.interface == "wl_output");
                let name = outputs.nth(index.parse().unwrap()).unwrap().name;
                let registry = globals.registry();
                registry.bind::<WlOutput, _, _>(name, 1, &qh, ())
            });
            let surface = compositor.create_surface(&qh, ());
            let role = shell.get_layer_surface(
                &surface,
                output.as_ref(),
                layer(args[0]),
                "wadi-test".into(),
                &qh,
                name.to_string(),
            );
            role.set_anchor(anchor(args[1]));
            role.set_size(number(2) as u32, number(3) as u32);
            role.set_exclusive_zone(number(4));
            surface.commit();
            let panel = Panel {
                kind: Kind::Panel(role),
                surface,
                size: (0, 0),
                color: color(5),
                patches: Vec::new(),
                child: None,
            };
            client.panels.insert(name.to_string(), panel);
        } else if matches!(*command, "close" | "unmap") {
            let panel = client.panels.remove(*name).ok_or("no such panel")?;
            if *command == "unmap" {
                panel.surface.attach(None, 0, 0);
                panel.surface.commit();
                queue.roundtrip(&mut client)?;
            }
            match &panel.kind {
                Kind::Panel(role) => role.destroy(),
                Kind::Popup(popup) => popup.destroy(),
            }
            panel.surface.destroy();
        } else if *command == "renew" {
            // As Qt does: the role ends first, then the surface empties. Here it
            // becomes a panel again, which never says that its size is free.
            let panel = client.panels.get_mut(*name).ok_or("no such panel")?;
            panel.role().destroy();
            panel.surface.attach(None, 0, 0);
            panel.surface.commit();
            panel.surface.commit();
            queue.roundtrip(&mut client)?;
            let role = shell.get_layer_surface(
                &client.panels[*name].surface,
                None,
                layer(args[0]),
                "wadi-test".into(),
                &qh,
                name.to_string(),
            );
            role.set_anchor(anchor("tblr"));
            let panel = client.panels.get_mut(*name).ok_or("no such panel")?;
            panel.surface.commit();
            panel.size = (0, 0);
            panel.kind = Kind::Panel(role);
        } else if *command == "sever" {
            // Its role stays behind.
            let panel = client.panels.remove(*name).ok_or("no such panel")?;
            panel.surface.destroy();
        } else if *command == "listen" {
            client.listen(&globals, &qh)?;
        } else if *command == "sync" {
            // Only takes what the host has sent.
        } else if *command == "popup" {
            client.popup(&globals, &compositor, name, args, &qh)?;
        } else {
            let shm = client.shm.clone();
            let panel = client.panels.get_mut(*name).ok_or("no such panel")?;
            let all = [0, 0, panel.size.0, panel.size.1];
            match *command {
                "patch" => {
                    let area = [0, 1, 2, 3].map(number);
                    panel.patches.retain(|(old, _)| *old != area);
                    panel.patches.push((area, color(4)));
                    panel.paint(&shm, area, &qh);
                }
                "fill" => {
                    panel.color = color(0);
                    panel.paint(&shm, all, &qh);
                }
                "child" => {
                    let surface = compositor.create_surface(&qh, ());
                    let child = subcompositor.get_subsurface(&surface, &panel.surface, &qh, ());
                    child.set_position(number(0), number(1));
                    child.set_desync();
                    let size = (number(2), number(3));
                    surface.attach(Some(&image(&shm, size, color(4), &[], &qh)), 0, 0);
                    surface.damage(0, 0, size.0, size.1);
                    surface.commit();
                    panel.surface.commit();
                    panel.child = Some((child, surface, size));
                }
                "tint" => {
                    let (_, surface, size) = panel.child.as_ref().ok_or("no child")?;
                    surface.attach(Some(&image(&shm, *size, color(0), &[], &qh)), 0, 0);
                    surface.damage(0, 0, size.0, size.1);
                    surface.commit();
                }
                "shift" => {
                    let (child, ..) = panel.child.as_ref().ok_or("no child")?;
                    child.set_position(number(0), number(1));
                    panel.surface.commit();
                }
                "drop" => {
                    let (child, surface, _) = panel.child.take().ok_or("no child")?;
                    child.destroy();
                    surface.destroy();
                }
                "size" => {
                    let size = (number(0) as u32, number(1) as u32);
                    panel.role().set_size(size.0, size.1);
                    panel.role().set_exclusive_zone(number(2));
                    panel.surface.commit();
                }
                "margin" => {
                    let [top, right, bottom, left] = [0, 1, 2, 3].map(number);
                    panel.role().set_margin(top, right, bottom, left);
                    panel.surface.commit();
                }
                "layer" => {
                    panel.role().set_layer(layer(args[0]));
                    panel.surface.commit();
                }
                "keys" => {
                    panel.role().set_keyboard_interactivity(match args[0] {
                        "none" => Keys::None,
                        "demand" => Keys::OnDemand,
                        "exclusive" => Keys::Exclusive,
                        other => panic!("unknown keyboard use {other}"),
                    });
                    panel.surface.commit();
                }
                // Nothing new, but the client waits for the next frame.
                "nothing" => {
                    panel.surface.frame(&qh, ());
                    panel.surface.commit();
                    let before = client.frames;
                    while client.frames == before {
                        queue.blocking_dispatch(&mut client)?;
                    }
                }
                // Two displays, out of step. One is often busy when a change comes.
                "race" => {
                    let names = [*name, args[0]];
                    for i in 0..number(1) as usize {
                        let panel = &client.panels[names[i % 2]];
                        let x = 8 + 4 * (i as i32 % 16);
                        let color = 0xff00_0000 | (i as u32 * 0x0003_0507);
                        let patches = [([x, 4, 40, 8], color)];
                        let buffer = image(&shm, panel.size, panel.color, &patches, &qh);
                        panel.surface.attach(Some(&buffer), 0, 0);
                        panel.surface.damage(0, 0, panel.size.0, panel.size.1);
                        panel.surface.commit();
                        queue.flush()?;
                        std::thread::sleep(std::time::Duration::from_millis(1 + i as u64 % 7));
                    }
                }
                // As many frames as asked, each with another small patch.
                "play" => {
                    for i in 0..number(0) {
                        let panel = client.panels.get_mut(*name).ok_or("no such panel")?;
                        let area = [8, 8, 60, 16];
                        let color = if i % 2 == 0 { 0xff00_0000 } else { 0xffff_ffff };
                        panel.patches.retain(|(old, _)| *old != area);
                        panel.patches.push((area, color));
                        panel.surface.frame(&qh, ());
                        panel.paint(&shm, area, &qh);
                        let before = client.frames;
                        while client.frames == before {
                            queue.blocking_dispatch(&mut client)?;
                        }
                    }
                }
                _ => return Err(format!("unknown command {command}").into()),
            }
        }
        // The first answers a new state, the second what was painted for it.
        queue.roundtrip(&mut client)?;
        queue.roundtrip(&mut client)?;
        println!("processed");
    }
    Ok(())
}
