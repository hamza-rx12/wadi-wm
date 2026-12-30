//! The open windows, for bars and window switchers. Every program may see
//! them, switch to them and close them, as the owner decided.
//! wlr-foreign-toplevel-management does all of that, and
//! ext-foreign-toplevel-list only names them.
use super::Host;
use smithay::{
    delegate_foreign_toplevel_list,
    output::Output,
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel::State,
        wayland_protocols_wlr::foreign_toplevel::v1::server::{
            zwlr_foreign_toplevel_handle_v1::{
                self as handle, State as Told, ZwlrForeignToplevelHandleV1 as Handle,
            },
            zwlr_foreign_toplevel_manager_v1::{
                self as manager, ZwlrForeignToplevelManagerV1 as Manager,
            },
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
            backend::{ClientId, ObjectId},
            protocol::wl_output::WlOutput,
        },
    },
    wayland::{
        compositor::with_states,
        foreign_toplevel_list::{
            ForeignToplevelHandle, ForeignToplevelListHandler, ForeignToplevelListState,
        },
        shell::xdg::XdgToplevelSurfaceData,
    },
};
use std::collections::BTreeMap;
use wadi::layout::WindowId;

/// A message holds 4096 bytes. Invalid text from an app grows when it is
/// decoded, and a longer message would disconnect whoever listens.
const TEXT: usize = 4000;

/// What programs were told about a window.
#[derive(PartialEq)]
struct Facts {
    title: String,
    app_id: String,
    /// The display that shows it, or that showed it last. A bar would
    /// otherwise lose the windows of hidden workspaces.
    output: Option<Output>,
    parent: Option<WindowId>,
    active: bool,
    fullscreen: bool,
    maximized: bool,
    minimized: bool,
}

struct Entry {
    facts: Facts,
    handles: Vec<Handle>,
    name: ForeignToplevelHandle,
}

/// The window of a handle, and the manager that gave it out. The window can be
/// gone. Its number is never used again.
pub(super) struct Link {
    id: WindowId,
    manager: ObjectId,
}

pub(super) struct Windows {
    names: ForeignToplevelListState,
    managers: Vec<Manager>,
    entries: BTreeMap<WindowId, Entry>,
    /// Something may differ from what programs were told. They hear of it once
    /// per wake, however often it changed.
    pub changed: bool,
}

impl Facts {
    fn states(&self) -> [(bool, Told); 4] {
        [
            (self.maximized, Told::Maximized),
            (self.minimized, Told::Minimized),
            (self.active, Told::Activated),
            (self.fullscreen, Told::Fullscreen),
        ]
    }

    /// Send what differs. Nothing counts for a program until `done`.
    fn tell(&self, handle: &Handle, old: Option<&Self>, parent: Option<&Handle>) {
        if old.is_none_or(|old| old.title != self.title) {
            handle.title(self.title.clone());
        }
        if old.is_none_or(|old| old.app_id != self.app_id) {
            handle.app_id(self.app_id.clone());
        }
        let before = old.and_then(|old| old.output.as_ref());
        if before != self.output.as_ref()
            && let Some(client) = handle.client()
        {
            for output in before.iter().flat_map(|o| o.client_outputs(&client)) {
                handle.output_leave(&output);
            }
            for output in self.output.iter().flat_map(|o| o.client_outputs(&client)) {
                handle.output_enter(&output);
            }
        }
        if old.is_none_or(|old| old.states() != self.states()) {
            let states = self.states().into_iter().filter(|(on, state)| {
                // The first version did not know it.
                *on && (*state != Told::Fullscreen || handle.version() >= 2)
            });
            handle.state(states.flat_map(|(_, s)| (s as u32).to_ne_bytes()).collect());
        }
        if old.map_or(self.parent.is_some(), |old| old.parent != self.parent)
            && handle.version() >= 3
        {
            handle.parent(parent);
        }
        handle.done();
    }
}

impl Windows {
    pub fn new(display: &DisplayHandle) -> Self {
        display.create_global::<Host, Manager, _>(3, ());
        Self {
            names: ForeignToplevelListState::new::<Host>(display),
            managers: Vec::new(),
            entries: BTreeMap::new(),
            changed: false,
        }
    }

    /// The handle of a window that this manager gave out, if it is still used.
    fn handle(&self, id: WindowId, manager: &ObjectId) -> Option<&Handle> {
        self.entries.get(&id)?.handles.iter().find(|h| {
            h.data::<Link>()
                .is_some_and(|link| link.manager == *manager)
        })
    }

    fn tell(&self, id: WindowId, old: Option<&Facts>) {
        let Some(entry) = self.entries.get(&id) else {
            return;
        };
        for handle in &entry.handles {
            let parent = entry
                .facts
                .parent
                .zip(handle.data::<Link>())
                .and_then(|(parent, link)| self.handle(parent, &link.manager));
            entry.facts.tell(handle, old, parent);
        }
    }

    /// `None` if the program just left.
    fn offer(display: &DisplayHandle, manager: &Manager, id: WindowId) -> Option<Handle> {
        let link = Link {
            id,
            manager: manager.id(),
        };
        let client = manager.client()?;
        let handle = client
            .create_resource::<Handle, _, Host>(display, manager.version(), link)
            .ok()?;
        manager.toplevel(&handle);
        Some(handle)
    }

    fn open(&mut self, display: &DisplayHandle, id: WindowId, facts: Facts) {
        let name = self
            .names
            .new_toplevel::<Host>(facts.title.as_str(), facts.app_id.as_str());
        let managers = self.managers.iter();
        let entry = Entry {
            handles: managers
                .filter_map(|manager| Self::offer(display, manager, id))
                .collect(),
            facts,
            name,
        };
        self.entries.insert(id, entry);
    }

    fn close(&mut self, id: WindowId) {
        if let Some(entry) = self.entries.remove(&id) {
            for handle in entry.handles {
                handle.closed();
            }
            // Smithay's remove_toplevel can remove another window.
            entry.name.send_closed();
            self.names.cleanup_closed_handles();
        }
    }
}

impl Host {
    pub(super) fn tell_windows(&mut self) {
        // A changed display has no focus until the window manager answers, and a
        // new one is not active yet. Without this, the active window would seem
        // to leave and come back.
        let unsettled = self.engine.busy() && self.engine.decisions().focus().is_none();
        if unsettled || !std::mem::take(&mut self.windows.changed) {
            return;
        }
        let listed = self.windows.entries.keys().copied();
        let gone: Vec<_> = listed.filter(|id| !self.mapped.contains_key(id)).collect();
        for id in gone {
            self.windows.close(id);
        }
        // Windows that others belong to have to exist first.
        let mut news = Vec::new();
        for &id in self.mapped.keys() {
            let Some(facts) = self.window_facts(id) else {
                continue;
            };
            match self.windows.entries.get_mut(&id) {
                Some(entry) if entry.facts == facts => {}
                Some(entry) => {
                    if (&entry.facts.title, &entry.facts.app_id) != (&facts.title, &facts.app_id) {
                        entry.name.send_title(&facts.title);
                        entry.name.send_app_id(&facts.app_id);
                        entry.name.send_done();
                    }
                    let active = facts.active;
                    let old = std::mem::replace(&mut entry.facts, facts);
                    news.push((active, id, Some(old)));
                }
                None => {
                    news.push((facts.active, id, None));
                    self.windows.open(&self.handle, id, facts);
                }
            }
        }
        // Some bars know one active window only, so the old one goes first.
        news.sort_by_key(|(active, ..)| *active);
        for (_, id, old) in &news {
            self.windows.tell(*id, old.as_ref());
        }
    }

    fn window_facts(&self, id: WindowId) -> Option<Facts> {
        let view = self.mapped.get(&id)?;
        let text = |text: &Option<String>| {
            let text = text.as_deref().unwrap_or_default();
            text[..text.floor_char_boundary(TEXT)].to_owned()
        };
        let (title, app_id) = with_states(view.top.wl_surface(), |states| {
            let role = states.data_map.get::<XdgToplevelSurfaceData>()?;
            let role = role.lock().ok()?;
            Some((text(&role.title), text(&role.app_id)))
        })
        .unwrap_or_default();
        let head = |id| self.outputs.get(id).map(|head| head.output.clone());
        let told = self.windows.entries.get(&id);
        let output = view.head.and_then(head).or_else(|| {
            let last = told.and_then(|entry| entry.facts.output.clone());
            last.filter(|o| self.outputs.heads.iter().any(|h| h.output == *o))
                .or_else(|| self.engine.decisions().active().and_then(head))
        });
        Some(Facts {
            title,
            app_id,
            output,
            parent: view.top.parent().and_then(|root| self.id(&root)),
            active: self.screen.is_none()
                && view
                    .top
                    .with_pending_state(|s| s.states.contains(State::Activated)),
            fullscreen: view.fullscreen,
            maximized: view.maximized,
            minimized: view.minimized,
        })
    }

    /// A program can learn of the windows before it knows this display.
    pub(super) fn announce_output(&mut self, output: &Output, bound: &WlOutput) {
        let client = bound.client();
        let entries = self.windows.entries.values();
        for entry in entries.filter(|entry| entry.facts.output.as_ref() == Some(output)) {
            for handle in entry.handles.iter().filter(|h| h.client() == client) {
                handle.output_enter(bound);
                handle.done();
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
        let manager = init.init(manager, ());
        let windows = &mut host.windows;
        for (&id, entry) in &mut windows.entries {
            entry.handles.extend(Windows::offer(display, &manager, id));
        }
        let id = manager.id();
        for entry in windows.entries.values() {
            let mut handles = entry.handles.iter().rev();
            if let Some(handle) =
                handles.find(|h| h.data::<Link>().is_some_and(|l| l.manager == id))
            {
                let parent = entry.facts.parent.and_then(|p| windows.handle(p, &id));
                entry.facts.tell(handle, None, parent);
            }
        }
        windows.managers.push(manager);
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
        if let manager::Request::Stop = request {
            // The handles it has still work.
            host.windows.managers.retain(|m| m != manager);
            manager.finished();
        }
    }
    fn destroyed(host: &mut Self, _: ClientId, manager: &Manager, _: &()) {
        host.windows.managers.retain(|m| m != manager);
    }
}

impl Dispatch<Handle, Link> for Host {
    fn request(
        host: &mut Self,
        _: &Client,
        handle: &Handle,
        request: handle::Request,
        link: &Link,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        use handle::Request as R;
        let Some(view) = host.mapped.get(&link.id) else {
            return;
        };
        if let R::SetRectangle { width, height, .. } = request
            && (width < 0 || height < 0)
        {
            handle.post_error(handle::Error::InvalidRectangle, "negative size");
            return;
        }
        let (top, fullscreen, minimized) = (view.top.clone(), view.fullscreen, view.minimized);
        // Nothing waits for the unlock, where it would come as a surprise.
        if host.screen.is_some() {
            return;
        }
        match request {
            R::Activate { .. } => host.activation.ask(link.id, false),
            R::Close => top.send_close(),
            R::SetFullscreen { .. } => host.activation.ask(link.id, true),
            // The app asked nothing, so it needs no answer if nothing changes.
            R::UnsetFullscreen if !fullscreen => host.activation.not_fullscreen(link.id),
            R::UnsetFullscreen => host.request_fullscreen(&top, false),
            R::SetMaximized => host.activation.maximize(link.id, true),
            R::UnsetMaximized => host.activation.maximize(link.id, false),
            R::SetMinimized => host.activation.minimize(link.id),
            R::UnsetMinimized if minimized => host.activation.ask(link.id, false),
            R::UnsetMinimized => host.activation.not_minimized(link.id),
            _ => {}
        }
    }
    fn destroyed(host: &mut Self, _: ClientId, handle: &Handle, link: &Link) {
        if let Some(entry) = host.windows.entries.get_mut(&link.id) {
            entry.handles.retain(|h| h != handle);
        }
    }
}

impl ForeignToplevelListHandler for Host {
    fn foreign_toplevel_list_state(&mut self) -> &mut ForeignToplevelListState {
        &mut self.windows.names
    }
}
delegate_foreign_toplevel_list!(Host);
