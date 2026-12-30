//! A window list on command, like that of a taskbar. Prints one line for each
//! `done`, and "processed" after the host answered a command.
#[path = "test-connection.rs"]
mod connection;
use std::{error::Error, io, io::Write};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, delegate_noop, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_compositor::WlCompositor,
        wl_output::{self, WlOutput},
        wl_registry,
        wl_seat::WlSeat,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1::{self as name, ExtForeignToplevelHandleV1 as Name},
    ext_foreign_toplevel_list_v1::{self as list, ExtForeignToplevelListV1 as List},
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1::{self as handle, ZwlrForeignToplevelHandleV1 as Handle},
    zwlr_foreign_toplevel_manager_v1::{self as manager, ZwlrForeignToplevelManagerV1 as Manager},
};

/// `a1` is the first window of the first list, `b1` that of the second.
struct Window {
    label: String,
    handle: Handle,
    title: Option<String>,
    app_id: Option<String>,
    outputs: Vec<WlOutput>,
    parent: String,
    states: Option<Vec<&'static str>>,
    closed: bool,
}

#[derive(Default)]
struct Client {
    managers: Vec<(Manager, usize)>,
    windows: Vec<Window>,
    names: Vec<(Name, [String; 3])>,
    outputs: Vec<(WlOutput, String)>,
    /// The displays that were bound, by the number of their global.
    bound: Vec<u32>,
}

delegate_noop!(Client: ignore WlSeat);
delegate_noop!(Client: ignore WlSurface);
delegate_noop!(Client: WlCompositor);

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

impl Dispatch<WlOutput, ()> for Client {
    fn event(
        client: &mut Self,
        output: &WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event {
            client.outputs.push((output.clone(), name));
        }
    }
}

impl Dispatch<Manager, ()> for Client {
    fn event(
        client: &mut Self,
        manager: &Manager,
        event: manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(list) = client.managers.iter().position(|(m, _)| m == manager) else {
            return println!("event for a finished list");
        };
        match event {
            manager::Event::Toplevel { toplevel } => {
                client.managers[list].1 += 1;
                let letter = char::from(b'a' + list as u8);
                client.windows.push(Window {
                    label: format!("{letter}{}", client.managers[list].1),
                    handle: toplevel,
                    title: None,
                    app_id: None,
                    outputs: Vec::new(),
                    parent: "-".into(),
                    states: None,
                    closed: false,
                });
            }
            manager::Event::Finished => println!("finished"),
            _ => {}
        }
    }
    event_created_child!(Client, Manager, [
        manager::EVT_TOPLEVEL_OPCODE => (Handle, ()),
    ]);
}

impl Dispatch<Handle, ()> for Client {
    fn event(
        client: &mut Self,
        handle: &Handle,
        event: handle::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use handle::Event as E;
        let labels = |handle: &Handle| {
            let found = client.windows.iter().find(|w| w.handle == *handle);
            found.map_or("?".into(), |w| w.label.clone())
        };
        let parent = match &event {
            E::Parent { parent } => Some(parent.as_ref().map_or("-".into(), labels)),
            _ => None,
        };
        let Some(window) = client.windows.iter_mut().find(|w| w.handle == *handle) else {
            return;
        };
        if window.closed {
            return println!("late {} {event:?}", window.label);
        }
        match event {
            E::Title { title } => window.title = Some(title),
            E::AppId { app_id } => window.app_id = Some(app_id),
            E::OutputEnter { output } => {
                assert!(!window.outputs.contains(&output), "entered twice");
                window.outputs.push(output);
            }
            E::OutputLeave { output } => {
                assert!(window.outputs.contains(&output), "left before it entered");
                window.outputs.retain(|o| *o != output);
            }
            E::State { state } => {
                let states = state.as_chunks::<4>().0.iter().map(|s| match s[0] {
                    0 => "maximized",
                    1 => "minimized",
                    2 => "active",
                    3 => "full",
                    _ => "unknown",
                });
                window.states = Some(states.collect());
            }
            E::Parent { .. } => window.parent = parent.unwrap_or_default(),
            E::Done => {
                let name = |o: &WlOutput| {
                    let known = client.outputs.iter().find(|(output, _)| output == o);
                    known.map_or("?", |(_, name)| name.as_str())
                };
                let outputs: Vec<_> = window.outputs.iter().map(name).collect();
                println!(
                    "window {}|{}|{}|{}|{}|{}",
                    window.label,
                    window.title.as_deref().unwrap_or("MISSING"),
                    window.app_id.as_deref().unwrap_or("MISSING"),
                    outputs.join(","),
                    window.parent,
                    window
                        .states
                        .as_ref()
                        .map_or("MISSING".into(), |s| s.join(",")),
                );
            }
            E::Closed => {
                window.closed = true;
                println!("closed {}", window.label);
            }
            _ => {}
        }
    }
}

impl Dispatch<List, ()> for Client {
    fn event(
        client: &mut Self,
        _: &List,
        event: list::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            list::Event::Toplevel { toplevel } => client.names.push((toplevel, Default::default())),
            list::Event::Finished => println!("names finished"),
            _ => {}
        }
    }
    event_created_child!(Client, List, [
        list::EVT_TOPLEVEL_OPCODE => (Name, ()),
    ]);
}

impl Dispatch<Name, ()> for Client {
    fn event(
        client: &mut Self,
        handle: &Name,
        event: name::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(i) = client.names.iter().position(|(n, _)| n == handle) else {
            return;
        };
        let [identifier, title, app] = &mut client.names[i].1;
        match event {
            name::Event::Identifier { identifier: new } => {
                assert!(identifier.is_empty() && (1..=32).contains(&new.len()));
                *identifier = new;
            }
            name::Event::Title { title: new } => *title = new,
            name::Event::AppId { app_id } => *app = app_id,
            name::Event::Done => println!("name {identifier}|{title}|{app}"),
            name::Event::Closed => {
                println!("unnamed {identifier}");
                client.names.remove(i).0.destroy();
            }
            _ => {}
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let conn = connection::private_connection()?;
    let (globals, mut queue) = registry_queue_init::<Client>(&conn)?;
    let qh = queue.handle();
    let seat: WlSeat = globals.bind(&qh, 1..=1, ())?;
    let compositor: WlCompositor = globals.bind(&qh, 1..=1, ())?;
    let mut client = Client::default();
    let mut names = None;
    println!("ready");
    for line in io::stdin().lines() {
        let line = line?;
        // Learn first what changed while this waited.
        queue.roundtrip(&mut client)?;
        let words: Vec<_> = line.split_whitespace().collect();
        let (command, args) = words.split_first().ok_or("empty command")?;
        let handle = |label: &str| {
            let window = client.windows.iter().find(|w| w.label == label);
            window
                .map(|w| w.handle.clone())
                .ok_or(format!("no window {label}"))
        };
        match *command {
            "list" => {
                let version = args.first().map_or(Ok(3), |v| v.parse())?;
                let manager = globals.bind(&qh, version..=version, ())?;
                client.managers.push((manager, 0));
            }
            "names" => names = Some(globals.bind::<List, _, _>(&qh, 1..=1, ())?),
            "names-stop" => names.as_ref().ok_or("no names")?.stop(),
            "outputs" => {
                for global in globals.contents().clone_list() {
                    if global.interface == WlOutput::interface().name
                        && !client.bound.contains(&global.name)
                    {
                        client.bound.push(global.name);
                        let _: WlOutput = globals.registry().bind(global.name, 4, &qh, ());
                    }
                }
            }
            "activate" => handle(args[0])?.activate(&seat),
            "close" => handle(args[0])?.close(),
            "full" => handle(args[0])?.set_fullscreen(None),
            "unfull" => handle(args[0])?.unset_fullscreen(),
            // Two requests that arrive together.
            "blink" => {
                handle(args[0])?.set_fullscreen(None);
                handle(args[0])?.unset_fullscreen();
            }
            "raise" => {
                handle(args[0])?.set_fullscreen(None);
                handle(args[0])?.activate(&seat);
            }
            "minimize" => handle(args[0])?.set_minimized(),
            "maximize" => handle(args[0])?.set_maximized(),
            "unminimize" => handle(args[0])?.unset_minimized(),
            "unmaximize" => handle(args[0])?.unset_maximized(),
            // Whatever comes last counts.
            "away" => {
                handle(args[0])?.activate(&seat);
                handle(args[0])?.set_minimized();
            }
            "back" => {
                handle(args[0])?.set_minimized();
                handle(args[0])?.activate(&seat);
            }
            "rectangle" => {
                let surface = compositor.create_surface(&qh, ());
                handle(args[0])?.set_rectangle(&surface, 0, 0, args[1].parse()?, 10);
            }
            "drop" => {
                handle(args[0])?.destroy();
                println!("closed {}", args[0]);
            }
            "stop" => client.managers.last().ok_or("no list")?.0.stop(),
            "sync" => {}
            other => return Err(format!("unknown command {other}").into()),
        }
        // The second sees what the first one changed in the host.
        queue.roundtrip(&mut client)?;
        queue.roundtrip(&mut client)?;
        println!("processed");
        io::stdout().flush()?;
    }
    Ok(())
}
