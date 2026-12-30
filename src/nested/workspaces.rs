//! The workspaces that the window manager reports, for bars. Every program
//! may see them and choose one, as with the window list.
use super::Host;
use smithay::{
    output::Output,
    reexports::{
        wayland_protocols::ext::workspace::v1::server::{
            ext_workspace_group_handle_v1::{
                self as group, ExtWorkspaceGroupHandleV1 as Group, GroupCapabilities,
            },
            ext_workspace_handle_v1::{
                self as handle, ExtWorkspaceHandleV1 as Handle, State, WorkspaceCapabilities,
            },
            ext_workspace_manager_v1::{self as manager, ExtWorkspaceManagerV1 as Manager},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
            backend::ClientId, protocol::wl_output::WlOutput,
        },
    },
};
use wadi::{desktop::OutputId, wm::Workspace};

/// The number is unique on its display only.
type Place = (OutputId, u32);

fn place(w: &Workspace) -> Place {
    (w.output, w.number)
}

/// What one manager object has. Objects that its program destroyed are gone
/// from here, and those of a removed workspace answer nothing.
struct Bar {
    manager: Manager,
    groups: Vec<(OutputId, Group)>,
    handles: Vec<(Place, Handle)>,
    /// Requests count together once they are committed.
    asked: Vec<Place>,
}

/// Everything that every bar was told.
#[derive(Default)]
struct Told {
    heads: Vec<(OutputId, Output)>,
    workspaces: Vec<Workspace>,
}

pub(super) struct Workspaces {
    bars: Vec<Bar>,
    told: Told,
}

impl Bar {
    /// Send what differs. Nothing counts for a program until `done`.
    fn tell(&mut self, display: &DisplayHandle, old: &Told, now: &Told) {
        // The program just left.
        let Some(client) = self.manager.client() else {
            return;
        };
        let groups = &mut self.groups;
        // Everything leaves its group before it goes.
        self.handles.retain(|(at, handle)| {
            let stays = now.workspaces.iter().any(|w| place(w) == *at);
            if !stays {
                if let Some((_, group)) = groups.iter().find(|(id, _)| *id == at.0) {
                    group.workspace_leave(handle);
                }
                handle.removed();
            }
            stays
        });
        groups.retain(|(id, group)| {
            let stays = now.heads.iter().any(|(head, _)| head == id);
            if !stays {
                let head = old.heads.iter().find(|(head, _)| head == id);
                for output in head.iter().flat_map(|(_, o)| o.client_outputs(&client)) {
                    group.output_leave(&output);
                }
                group.removed();
            }
            stays
        });
        for (id, output) in &now.heads {
            if old.heads.iter().any(|(head, _)| head == id) {
                continue;
            }
            let Ok(group) = client.create_resource::<Group, _, Host>(display, 1, ()) else {
                return;
            };
            self.manager.workspace_group(&group);
            group.capabilities(GroupCapabilities::empty());
            for output in output.client_outputs(&client) {
                group.output_enter(&output);
            }
            groups.push((*id, group));
        }
        for w in &now.workspaces {
            let state = if w.shown {
                State::Active
            } else {
                State::empty()
            };
            let name = || match w.name.as_str() {
                "" => w.number.to_string(),
                name => name.to_owned(),
            };
            let Some(before) = old.workspaces.iter().find(|o| place(o) == place(w)) else {
                let Ok(handle) = client.create_resource::<Handle, _, Host>(display, 1, ()) else {
                    return;
                };
                self.manager.workspace(&handle);
                handle.name(name());
                handle.coordinates(w.number.to_ne_bytes().to_vec());
                handle.state(state);
                handle.capabilities(WorkspaceCapabilities::Activate);
                if let Some((_, group)) = groups.iter().find(|(id, _)| *id == w.output) {
                    group.workspace_enter(&handle);
                }
                self.handles.push((place(w), handle));
                continue;
            };
            if let Some((_, handle)) = self.handles.iter().find(|(at, _)| *at == place(w)) {
                if before.name != w.name {
                    handle.name(name());
                }
                if before.shown != w.shown {
                    handle.state(state);
                }
            }
        }
        self.manager.done();
    }
}

impl Workspaces {
    pub fn new(display: &DisplayHandle) -> Self {
        display.create_global::<Host, Manager, _>(1, ());
        Self {
            bars: Vec::new(),
            told: Told::default(),
        }
    }
}

impl Host {
    pub(super) fn tell_workspaces(&mut self) {
        let reported = self.engine.decisions().workspaces();
        let told = &self.workspaces.told;
        let heads = || self.outputs.heads.iter().map(|h| (h.id, &h.output));
        let same = told.heads.iter().map(|(id, o)| (*id, o)).eq(heads());
        // A new display is empty until the window manager answers, and the
        // workspaces of an unplugged one are nowhere.
        if same && told.workspaces == reported || !same && self.engine.busy() {
            return;
        }
        let now = Told {
            heads: heads().map(|(id, output)| (id, output.clone())).collect(),
            workspaces: reported.to_vec(),
        };
        let old = std::mem::replace(&mut self.workspaces.told, now);
        for bar in &mut self.workspaces.bars {
            bar.tell(&self.handle, &old, &self.workspaces.told);
        }
    }

    /// A program can learn of the workspaces before it knows this display.
    pub(super) fn announce_group(&mut self, output: &Output, bound: &WlOutput) {
        let told = &self.workspaces.told;
        let Some((id, _)) = told.heads.iter().find(|(_, o)| o == output) else {
            return;
        };
        let client = bound.client();
        let bars = self.workspaces.bars.iter();
        for bar in bars.filter(|bar| bar.manager.client() == client) {
            if let Some((_, group)) = bar.groups.iter().find(|(head, _)| head == id) {
                group.output_enter(bound);
                bar.manager.done();
            }
        }
    }
}

impl GlobalDispatch<Manager, ()> for Host {
    fn bind(
        host: &mut Self,
        display: &DisplayHandle,
        _: &Client,
        manager: New<Manager>,
        _: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        let mut bar = Bar {
            manager: init.init(manager, ()),
            groups: Vec::new(),
            handles: Vec::new(),
            asked: Vec::new(),
        };
        bar.tell(display, &Told::default(), &host.workspaces.told);
        host.workspaces.bars.push(bar);
    }
}

impl Dispatch<Manager, ()> for Host {
    fn request(
        host: &mut Self,
        _: &Client,
        manager: &Manager,
        request: manager::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let bars = &mut host.workspaces.bars;
        let Some(i) = bars.iter().position(|bar| bar.manager == *manager) else {
            return;
        };
        match request {
            manager::Request::Commit => {
                let asked = std::mem::take(&mut bars[i].asked);
                // Nothing waits for the unlock, where it would come as a surprise.
                if host.screen.is_none() {
                    for (output, number) in asked {
                        host.activation.show(output, number);
                    }
                }
            }
            manager::Request::Stop => {
                // Without it, the rest has no way to commit or to hear `done`.
                bars.remove(i);
                manager.finished();
            }
            _ => {}
        }
    }
    fn destroyed(host: &mut Self, _: ClientId, manager: &Manager, _: &()) {
        host.workspaces.bars.retain(|bar| bar.manager != *manager);
    }
}

impl Dispatch<Group, ()> for Host {
    // Creating workspaces is not offered, and such requests are ignored.
    fn request(
        _: &mut Self,
        _: &Client,
        _: &Group,
        _: group::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
    fn destroyed(host: &mut Self, _: ClientId, group: &Group, _: &()) {
        for bar in &mut host.workspaces.bars {
            bar.groups.retain(|(_, g)| g != group);
        }
    }
}

impl Dispatch<Handle, ()> for Host {
    fn request(
        host: &mut Self,
        _: &Client,
        handle: &Handle,
        request: handle::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        // Only this one is offered. The rest is ignored.
        let handle::Request::Activate = request else {
            return;
        };
        for bar in &mut host.workspaces.bars {
            if let Some(&(at, _)) = bar.handles.iter().find(|(_, h)| h == handle) {
                // The last one gets the focus.
                bar.asked.retain(|other| *other != at);
                bar.asked.push(at);
            }
        }
    }
    fn destroyed(host: &mut Self, _: ClientId, handle: &Handle, _: &()) {
        for bar in &mut host.workspaces.bars {
            bar.handles.retain(|(_, h)| h != handle);
        }
    }
}
