//! Single-seat clipboard and primary selection, which is what a middle click
//! pastes. Payload bytes flow directly between clients.
//! Smithay 0.7.1's default SetSelection ignores the serial, and its offer
//! object doesn't recheck focus on Receive. Keep both checks together here.
use super::Host;
use smithay::{
    reexports::wayland_protocols::ext::data_control::v1::server::{
        ext_data_control_device_v1::{self as control, ExtDataControlDeviceV1 as Control},
        ext_data_control_manager_v1::{self as tools, ExtDataControlManagerV1 as ToolManager},
        ext_data_control_offer_v1::{self as tool_offer, ExtDataControlOfferV1 as ToolOffer},
        ext_data_control_source_v1::{self as tool_source, ExtDataControlSourceV1 as ToolSource},
    },
    reexports::wayland_server::{
        Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
        backend::ClientId,
        protocol::{
            wl_data_device::{self as device, WlDataDevice as Device},
            wl_data_device_manager::{self as manager, DndAction, WlDataDeviceManager as Manager},
            wl_data_offer::{self as offer, WlDataOffer as Offer},
            wl_data_source::{self as source, WlDataSource as Source},
            wl_surface::WlSurface,
        },
    },
    utils::Serial,
};
use std::{
    collections::VecDeque,
    os::fd::AsFd,
    sync::Mutex,
    time::{Duration, Instant},
};

mod drag;
mod primary;
pub(super) use drag::ICON_ROLE;
use primary::{Device as PrimaryDevice, Source as PrimarySource};

#[derive(Default)]
pub(super) struct Types {
    names: Vec<String>,
    used: bool,
    /// Some apps add types after the drag has started.
    dragged: bool,
    /// Only a drag has these.
    actions: Option<DndAction>,
}
impl Types {
    /// A source serves one selection, once.
    fn take(this: &Mutex<Self>) -> Option<Vec<String>> {
        let mut this = this.lock().ok()?;
        (!std::mem::replace(&mut this.used, true)).then(|| std::mem::take(&mut this.names))
    }
    fn add(this: &Mutex<Self>, name: String) {
        if let Ok(mut this) = this.lock()
            && (!this.used || this.dragged)
            && !this.names.contains(&name)
        {
            this.names.push(name);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Clipboard,
    /// The text selected last.
    Primary,
}

#[derive(Default)]
struct Slot {
    selection: Option<(Owner, Vec<String>)>,
    /// Offers of an earlier selection are worthless.
    generation: u64,
}

/// The latest events that an app can name as the reason for a request.
#[derive(Default)]
struct Events(VecDeque<(u32, Option<Instant>)>);
impl Events {
    fn push(&mut self, serial: Serial, input: bool) {
        if self.0.len() == 32 {
            self.0.pop_front();
        }
        self.0.push_back((serial.into(), input.then(Instant::now)));
    }
}

/// An app that was clicked, but does not have the keyboard. Often the answer of
/// the window manager is still on its way, and a panel may never get it.
struct Clicked {
    client: Client,
    events: Events,
    pastes: bool,
}

pub(super) struct Clipboard {
    display: DisplayHandle,
    devices: Vec<Device>,
    primaries: Vec<PrimaryDevice>,
    focus: Option<Client>,
    events: Events,
    /// Until the next input elsewhere.
    clicked: Option<Clicked>,
    slots: [Slot; 2],
    controls: Vec<Control>,
    drags: drag::Drags,
    locked: bool,
}

/// Clipboard tools own a selection the same way as focused windows do.
#[derive(PartialEq)]
enum Owner {
    Window(Source),
    Primary(PrimarySource),
    Tool(ToolSource),
}
impl Owner {
    fn cancelled(&self) {
        match self {
            Self::Window(source) => source.cancelled(),
            Self::Primary(source) => source.cancelled(),
            Self::Tool(source) => source.cancelled(),
        }
    }
    fn send(&self, name: String, fd: std::os::fd::BorrowedFd<'_>) {
        match self {
            Self::Window(source) => source.send(name, fd),
            Self::Primary(source) => source.send(name, fd),
            Self::Tool(source) => source.send(name, fd),
        }
    }
}

impl Clipboard {
    pub fn new(display: &DisplayHandle) -> Self {
        display.create_global::<Host, Manager, _>(3, ());
        display.create_global::<Host, ToolManager, _>(1, ());
        primary::create(display);
        Self {
            display: display.clone(),
            devices: vec![],
            primaries: vec![],
            focus: None,
            events: Default::default(),
            clicked: None,
            slots: Default::default(),
            controls: vec![],
            drags: Default::default(),
            locked: false,
        }
    }
    /// A key for the focused app.
    pub fn key(&mut self, serial: Serial, asks: bool) {
        self.events.push(serial, asks);
        if asks {
            self.clicked = None;
        }
    }
    /// A button for the app at the pointer. Call it before the app hears of
    /// it, which can look for something to paste at once.
    pub fn button(&mut self, target: &WlSurface, serial: Serial, pastes: bool) {
        let Some(client) = target.client() else {
            return;
        };
        if self.focus.as_ref() == Some(&client) {
            self.events.push(serial, true);
            self.clicked = None;
            return;
        }
        let clicked = match &mut self.clicked {
            Some(clicked) if clicked.client == client => clicked,
            other => other.insert(Clicked {
                client: client.clone(),
                events: Default::default(),
                pastes: false,
            }),
        };
        clicked.events.push(serial, true);
        if pastes && !std::mem::replace(&mut clicked.pastes, true) {
            self.offer_primary(&client);
        }
    }
    pub fn focus(&mut self, root: Option<&WlSurface>, serial: Serial) {
        let client = root.and_then(Resource::client);
        if client != self.focus {
            let clicked = self.clicked.take();
            self.events = clicked
                .filter(|c| client.as_ref() == Some(&c.client))
                .map(|c| c.events)
                .unwrap_or_default();
            self.focus = client.clone();
            // The selections did not change, so only this app needs them.
            if let Some(client) = client {
                for device in &self.devices {
                    if device.client().as_ref() == Some(&client) {
                        self.advertise(device);
                    }
                }
                self.offer_primary(&client);
            }
        }
        self.events.push(serial, false);
    }
    fn offer_primary(&self, client: &Client) {
        for device in &self.primaries {
            if device.client().as_ref() == Some(client) {
                self.advertise_primary(device);
            }
        }
    }
    pub fn focused(&self, client: &ClientId) -> bool {
        self.focus.as_ref().is_some_and(|c| c.id() == *client)
    }
    fn events(&self, client: &ClientId) -> Option<&Events> {
        if self.focused(client) {
            return Some(&self.events);
        }
        let clicked = self.clicked.as_ref()?;
        (clicked.client.id() == *client).then_some(&clicked.events)
    }
    /// Whether this names a recent event of an app that the user works with.
    pub fn recent(&self, client: &ClientId, serial: u32) -> bool {
        self.events(client)
            .is_some_and(|e| e.0.iter().any(|(s, _)| *s == serial))
    }
    /// The same, but only for keys and buttons. Getting the focus is no input.
    pub fn input(&self, client: &ClientId, serial: u32, age: Duration) -> bool {
        self.events(client).is_some_and(|e| {
            e.0.iter()
                .any(|(s, at)| *s == serial && at.is_some_and(|at| at.elapsed() < age))
        })
    }
    fn refresh_all(&mut self) {
        self.refresh(Kind::Clipboard);
        self.refresh(Kind::Primary);
    }
    fn refresh(&mut self, kind: Kind) {
        self.slots[kind as usize].generation += 1;
        match kind {
            Kind::Clipboard => self.devices.iter().for_each(|d| self.advertise(d)),
            Kind::Primary => self
                .primaries
                .iter()
                .for_each(|d| self.advertise_primary(d)),
        }
        for device in &self.controls {
            self.report(device, kind);
        }
    }
    fn lost(&mut self, kind: Kind, owner: &Owner) {
        let slot = &mut self.slots[kind as usize];
        if slot.selection.as_ref().is_some_and(|(s, _)| s == owner) {
            slot.selection = None;
            self.refresh(kind);
        }
    }
    fn replace(&mut self, kind: Kind, next: Option<(Owner, Vec<String>)>) {
        let slot = &mut self.slots[kind as usize];
        if let Some((old, _)) = std::mem::replace(&mut slot.selection, next) {
            old.cancelled();
        }
        self.refresh(kind);
    }
    /// The owner, if this offer is still current and has the type.
    fn find(&self, kind: Kind, generation: u64, name: &String) -> Option<&Owner> {
        let slot = &self.slots[kind as usize];
        let (owner, types) = slot.selection.as_ref()?;
        (slot.generation == generation && types.contains(name)).then_some(owner)
    }
    /// Clipboard tools need no focus, so a lock has to close them off.
    pub fn lock(&mut self, locked: bool) {
        if self.locked != locked {
            self.locked = locked;
            self.clicked = None;
            self.refresh_all();
        }
    }
    fn report(&self, device: &Control, kind: Kind) {
        let slot = &self.slots[kind as usize];
        let types = slot.selection.as_ref().filter(|_| !self.locked);
        let offer = types.and_then(|(_, types)| {
            let offer = device
                .client()?
                .create_resource::<ToolOffer, _, Host>(
                    &self.display,
                    device.version(),
                    (kind, slot.generation),
                )
                .ok()?;
            device.data_offer(&offer);
            for name in types {
                offer.offer(name.clone());
            }
            Some(offer)
        });
        match kind {
            Kind::Clipboard => device.selection(offer.as_ref()),
            Kind::Primary => device.primary_selection(offer.as_ref()),
        }
    }
    fn advertise(&self, device: &Device) {
        let Some(client) = self
            .focus
            .as_ref()
            .filter(|c| device.client().as_ref() == Some(*c))
        else {
            return;
        };
        let slot = &self.slots[Kind::Clipboard as usize];
        if let Some((_, types)) = &slot.selection {
            if let Ok(offer) = client.create_resource::<Offer, _, Host>(
                &self.display,
                device.version(),
                slot.generation,
            ) {
                device.data_offer(&offer);
                for name in types {
                    offer.offer(name.clone());
                }
                device.selection(Some(&offer));
            }
        } else {
            device.selection(None);
        }
    }
}

impl GlobalDispatch<Manager, ()> for Host {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        id: New<Manager>,
        _: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(id, ());
    }
}
impl Dispatch<Manager, ()> for Host {
    fn request(
        host: &mut Self,
        _: &Client,
        _: &Manager,
        request: manager::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            manager::Request::CreateDataSource { id } => {
                init.init(id, Mutex::new(Types::default()));
            }
            manager::Request::GetDataDevice { id, seat } => {
                let d = init.init(id, ());
                if host.seat.owns(&seat) {
                    host.clipboard.advertise(&d);
                    host.clipboard.devices.push(d);
                }
            }
            _ => {}
        }
    }
}
impl Dispatch<Device, ()> for Host {
    fn request(
        host: &mut Self,
        client: &Client,
        device: &Device,
        request: device::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let (source, serial) = match request {
            device::Request::SetSelection { source, serial } => (source, serial),
            device::Request::StartDrag {
                source,
                origin,
                icon,
                serial,
            } => {
                return host.start_drag(client, device, (source, origin, icon), serial.into());
            }
            _ => return,
        };
        let c = &mut host.clipboard;
        if !c.recent(&client.id(), serial) || !c.devices.contains(device) {
            return;
        }
        let next = match source {
            Some(source) => {
                if source.data().is_some_and(Types::drags) {
                    source.post_error(source::Error::InvalidSource, "this is for a drag");
                    return;
                }
                let Some(names) = source.data().and_then(Types::take) else {
                    return;
                };
                Some((Owner::Window(source), names))
            }
            None => None,
        };
        c.replace(Kind::Clipboard, next);
    }
    fn destroyed(host: &mut Self, _: ClientId, d: &Device, _: &()) {
        host.clipboard.devices.retain(|v| v != d);
    }
}
impl Dispatch<Source, Mutex<Types>> for Host {
    fn request(
        _: &mut Self,
        _: &Client,
        source: &Source,
        request: source::Request,
        types: &Mutex<Types>,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        match request {
            source::Request::Offer { mime_type } => Types::add(types, mime_type),
            source::Request::SetActions { dnd_actions } => {
                Types::set_actions(types, source, dnd_actions);
            }
            _ => {}
        }
    }
    fn destroyed(host: &mut Self, _: ClientId, source: &Source, _: &Mutex<Types>) {
        host.forget_source(source);
        host.clipboard
            .lost(Kind::Clipboard, &Owner::Window(source.clone()));
    }
}
impl Dispatch<Offer, u64> for Host {
    fn request(
        host: &mut Self,
        client: &Client,
        offer: &Offer,
        request: offer::Request,
        generation: &u64,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        match request {
            offer::Request::Finish => {
                offer.post_error(offer::Error::InvalidFinish, "this is no drag");
                return;
            }
            offer::Request::SetActions { .. } => {
                offer.post_error(offer::Error::InvalidOffer, "this is no drag");
                return;
            }
            _ => {}
        }
        let c = &host.clipboard;
        if let offer::Request::Receive { mime_type, fd } = request
            && c.focus.as_ref() == Some(client)
            && let Some(owner) = c.find(Kind::Clipboard, *generation, &mime_type)
        {
            owner.send(mime_type, fd.as_fd());
        }
    }
}

// ext-data-control-v1 lets tools such as wl-copy and clipboard managers work
// without a window.
impl GlobalDispatch<ToolManager, ()> for Host {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        id: New<ToolManager>,
        _: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(id, ());
    }
}
impl Dispatch<ToolManager, ()> for Host {
    fn request(
        host: &mut Self,
        _: &Client,
        _: &ToolManager,
        request: tools::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        match request {
            tools::Request::CreateDataSource { id } => {
                init.init(id, Mutex::new(Types::default()));
            }
            tools::Request::GetDataDevice { id, seat } => {
                let device = init.init(id, ());
                if host.seat.owns(&seat) {
                    host.clipboard.report(&device, Kind::Clipboard);
                    host.clipboard.report(&device, Kind::Primary);
                    host.clipboard.controls.push(device);
                }
            }
            _ => {}
        }
    }
}
impl Dispatch<Control, ()> for Host {
    fn request(
        host: &mut Self,
        _: &Client,
        device: &Control,
        request: control::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let (source, kind) = match request {
            control::Request::SetSelection { source } => (source, Kind::Clipboard),
            control::Request::SetPrimarySelection { source } => (source, Kind::Primary),
            _ => return,
        };
        let next = match source {
            Some(source) => {
                let Some(names) = source.data().and_then(Types::take) else {
                    device.post_error(control::Error::UsedSource, "source was already used");
                    return;
                };
                Some((Owner::Tool(source), names))
            }
            None => None,
        };
        if host.clipboard.controls.contains(device) {
            host.clipboard.replace(kind, next);
        }
    }
    fn destroyed(host: &mut Self, _: ClientId, device: &Control, _: &()) {
        host.clipboard.controls.retain(|d| d != device);
    }
}
impl Dispatch<ToolSource, Mutex<Types>> for Host {
    fn request(
        _: &mut Self,
        _: &Client,
        source: &ToolSource,
        request: tool_source::Request,
        types: &Mutex<Types>,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let tool_source::Request::Offer { mime_type } = request
            && let Ok(mut types) = types.lock()
        {
            if types.used {
                source.post_error(tool_source::Error::InvalidOffer, "source is already in use");
            } else if !types.names.contains(&mime_type) {
                types.names.push(mime_type);
            }
        }
    }
    fn destroyed(host: &mut Self, _: ClientId, source: &ToolSource, _: &Mutex<Types>) {
        // It can own either.
        let owner = Owner::Tool(source.clone());
        host.clipboard.lost(Kind::Clipboard, &owner);
        host.clipboard.lost(Kind::Primary, &owner);
    }
}
impl Dispatch<ToolOffer, (Kind, u64)> for Host {
    fn request(
        host: &mut Self,
        _: &Client,
        _: &ToolOffer,
        request: tool_offer::Request,
        (kind, generation): &(Kind, u64),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let c = &host.clipboard;
        if let tool_offer::Request::Receive { mime_type, fd } = request
            && !c.locked
            && let Some(owner) = c.find(*kind, *generation, &mime_type)
        {
            owner.send(mime_type, fd.as_fd());
        }
    }
}
