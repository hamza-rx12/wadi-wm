//! A bar with workspaces, on command. Prints every workspace at each `done`,
//! and "processed" after the host answered a command. A broken rule of
//! ext-workspace ends it.
#[path = "test-connection.rs"]
mod connection;
use std::{collections::BTreeSet, error::Error, io, io::Write};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_output::{self, WlOutput},
        wl_registry,
    },
};
use wayland_protocols::ext::workspace::v1::client::{
    ext_workspace_group_handle_v1::{self as group, ExtWorkspaceGroupHandleV1 as Group},
    ext_workspace_handle_v1::{self as handle, ExtWorkspaceHandleV1 as Handle},
    ext_workspace_manager_v1::{self as manager, ExtWorkspaceManagerV1 as Manager},
};

struct Display {
    list: usize,
    group: Group,
    outputs: Vec<WlOutput>,
    members: Vec<Handle>,
    offers: Option<u32>,
    removed: bool,
}

struct Workspace {
    list: usize,
    handle: Handle,
    name: Option<String>,
    position: Option<Vec<u8>>,
    state: Option<u32>,
    offers: Option<u32>,
    removed: bool,
}

#[derive(Default)]
struct Client {
    managers: Vec<Manager>,
    displays: Vec<Display>,
    workspaces: Vec<Workspace>,
    outputs: Vec<(WlOutput, String)>,
    /// The displays that were bound, by the number of their global.
    bound: Vec<u32>,
}

impl Client {
    fn name(&self, display: &Display) -> String {
        let name = |o: &WlOutput| {
            let known = self.outputs.iter().find(|(output, _)| output == o);
            known.map_or("?".into(), |(_, name)| name.clone())
        };
        display.outputs.iter().map(name).collect()
    }

    /// `a` is the first list. A star marks a workspace that is shown.
    fn print(&self, list: usize) {
        let mut line = format!("spaces {}", char::from(b'a' + list as u8));
        let mut members = 0;
        for display in self.displays.iter().filter(|d| d.list == list) {
            assert!(!display.removed);
            assert_eq!(display.offers, Some(0), "capabilities of a group");
            let mut found: Vec<_> = display
                .members
                .iter()
                .map(|member| {
                    let w = self.workspaces.iter().find(|w| w.handle == *member);
                    let w = w.expect("a member that nobody announced");
                    assert_eq!((w.list, w.removed, w.offers), (list, false, Some(1)));
                    let position = w.position.as_deref().expect("coordinates");
                    let position = u32::from_ne_bytes(position.try_into().expect("one number"));
                    let shown = match w.state.expect("state") {
                        0 => "",
                        1 => "*",
                        other => panic!("state {other}"),
                    };
                    (
                        position,
                        format!("{}{shown}", w.name.as_ref().expect("name")),
                    )
                })
                .collect();
            members += found.len();
            found.sort();
            let unique: BTreeSet<_> = found.iter().map(|(position, _)| position).collect();
            assert_eq!(unique.len(), found.len(), "coordinates used twice");
            let names: Vec<_> = found.into_iter().map(|(_, name)| name).collect();
            line += &format!("|{}:{}", self.name(display), names.join(","));
        }
        let all = self
            .workspaces
            .iter()
            .filter(|w| w.list == list && !w.removed);
        assert_eq!(all.count(), members, "a workspace without a group");
        println!("{line}");
    }

    fn handles(&self, places: &[&str]) -> Result<Vec<Handle>, Box<dyn Error>> {
        places
            .iter()
            .map(|place| {
                let mut parts = place.split(':');
                let mut part = || parts.next().ok_or("expected list:display:name");
                let (list, output, name) = (part()?, part()?, part()?);
                let list = usize::from(list.as_bytes()[0] - b'a');
                let display = self
                    .displays
                    .iter()
                    .find(|d| d.list == list && self.name(d) == output);
                let members = &display.ok_or(format!("no display {place}"))?.members;
                let mut all = self.workspaces.iter();
                let found =
                    all.find(|w| members.contains(&w.handle) && w.name.as_deref() == Some(name));
                Ok(found.ok_or(format!("no workspace {place}"))?.handle.clone())
            })
            .collect()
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
        let list = client.managers.iter().position(|m| m == manager);
        // The first list can arrive before bind returns its object here.
        let list = list.unwrap_or(client.managers.len());
        match event {
            manager::Event::WorkspaceGroup { workspace_group } => client.displays.push(Display {
                list,
                group: workspace_group,
                outputs: Vec::new(),
                members: Vec::new(),
                offers: None,
                removed: false,
            }),
            manager::Event::Workspace { workspace } => client.workspaces.push(Workspace {
                list,
                handle: workspace,
                name: None,
                position: None,
                state: None,
                offers: None,
                removed: false,
            }),
            manager::Event::Done => client.print(list),
            manager::Event::Finished => println!("finished"),
            _ => {}
        }
    }
    event_created_child!(Client, Manager, [
        manager::EVT_WORKSPACE_GROUP_OPCODE => (Group, ()),
        manager::EVT_WORKSPACE_OPCODE => (Handle, ()),
    ]);
}

impl Dispatch<Group, ()> for Client {
    fn event(
        client: &mut Self,
        group: &Group,
        event: group::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use group::Event as E;
        let i = client.displays.iter().position(|d| d.group == *group);
        let i = i.expect("an event for a group that is gone");
        let elsewhere = |w: &Handle| client.displays.iter().any(|d| d.members.contains(w));
        if let E::WorkspaceEnter { workspace } = &event {
            assert!(!elsewhere(workspace), "in two groups");
        }
        let display = &mut client.displays[i];
        match event {
            E::Capabilities { capabilities } => {
                assert_eq!(display.offers.replace(capabilities.into()), None);
            }
            E::OutputEnter { output } => {
                assert!(!display.outputs.contains(&output), "entered twice");
                display.outputs.push(output);
            }
            E::OutputLeave { output } => {
                assert!(display.outputs.contains(&output), "left before it entered");
                display.outputs.retain(|o| *o != output);
            }
            E::WorkspaceEnter { workspace } => display.members.push(workspace),
            E::WorkspaceLeave { workspace } => {
                assert!(
                    display.members.contains(&workspace),
                    "left before it entered"
                );
                display.members.retain(|w| *w != workspace);
            }
            E::Removed => {
                assert!(display.members.is_empty() && display.outputs.is_empty());
                client.displays.remove(i).group.destroy();
            }
            _ => {}
        }
    }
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
        let member = client.displays.iter().any(|d| d.members.contains(handle));
        let mut all = client.workspaces.iter_mut();
        let workspace = all
            .find(|w| w.handle == *handle)
            .expect("a known workspace");
        assert!(!workspace.removed, "an event after it was removed");
        match event {
            E::Id { .. } => panic!("an id would promise that it stays"),
            E::Name { name } => workspace.name = Some(name),
            E::Coordinates { coordinates } => workspace.position = Some(coordinates),
            E::State { state } => workspace.state = Some(state.into()),
            E::Capabilities { capabilities } => {
                assert_eq!(workspace.offers.replace(capabilities.into()), None);
            }
            // The object stays, to see that its requests do nothing.
            E::Removed => {
                assert!(!member, "removed while in a group");
                workspace.removed = true;
            }
            _ => {}
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let conn = connection::private_connection()?;
    let (globals, mut queue) = registry_queue_init::<Client>(&conn)?;
    let qh = queue.handle();
    let mut client = Client::default();
    println!("ready");
    for line in io::stdin().lines() {
        let line = line?;
        // Learn first what changed while this waited.
        queue.roundtrip(&mut client)?;
        let words: Vec<_> = line.split_whitespace().collect();
        let (command, args) = words.split_first().ok_or("empty command")?;
        let last = || client.managers.last().ok_or("no list");
        match *command {
            "list" => {
                let manager = globals.bind(&qh, 1..=1, ())?;
                client.managers.push(manager);
            }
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
            // Several count together. `ask` does not commit them.
            "go" | "ask" => {
                client.handles(args)?.iter().for_each(Handle::activate);
                if *command == "go" {
                    last()?.commit();
                }
            }
            "commit" => last()?.commit(),
            // Every workspace that is gone.
            "stale" => {
                let gone = client.workspaces.iter().filter(|w| w.removed);
                let count = gone.map(|w| w.handle.activate()).count();
                last()?.commit();
                println!("asked {count}");
            }
            // Much faster than a window manager can follow.
            "flood" => {
                let handles = client.handles(args)?;
                for i in 0..2000 {
                    handles[i % handles.len()].activate();
                    last()?.commit();
                }
            }
            // Nothing of this is offered.
            "odd" => {
                let handle = &client.handles(&args[..1])?[0];
                let group = client.displays.last().ok_or("no display")?.group.clone();
                handle.deactivate();
                handle.assign(&group);
                handle.remove();
                group.create_workspace("mine".into());
                last()?.commit();
            }
            "drop" => {
                let handle = client.handles(&args[..1])?.remove(0);
                handle.destroy();
                client
                    .displays
                    .iter_mut()
                    .for_each(|d| d.members.retain(|w| *w != handle));
                client.workspaces.retain(|w| w.handle != handle);
            }
            "stop" => last()?.stop(),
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
