//! Single-seat core selection. Payload bytes flow directly between clients.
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
            wl_data_device_manager::{self as manager, WlDataDeviceManager as Manager},
            wl_data_offer::{self as offer, WlDataOffer as Offer},
            wl_data_source::{self as source, WlDataSource as Source},
            wl_surface::WlSurface,
        },
    },
    utils::Serial,
};
use std::{collections::VecDeque, os::fd::AsFd, sync::Mutex};

#[derive(Default)]
pub(super) struct Types {
    names: Vec<String>,
    used: bool,
}

pub(super) struct Clipboard {
    display: DisplayHandle,
    devices: Vec<Device>,
    focus: Option<Client>,
    serials: VecDeque<u32>,
    selection: Option<(Owner, Vec<String>)>,
    generation: u64,
    controls: Vec<Control>,
    locked: bool,
}

/// Clipboard tools own a selection the same way as focused windows do.
#[derive(PartialEq)]
enum Owner {
    Window(Source),
    Tool(ToolSource),
}
impl Owner {
    fn cancelled(&self) {
        match self {
            Self::Window(source) => source.cancelled(),
            Self::Tool(source) => source.cancelled(),
        }
    }
    fn send(&self, name: String, fd: std::os::fd::BorrowedFd<'_>) {
        match self {
            Self::Window(source) => source.send(name, fd),
            Self::Tool(source) => source.send(name, fd),
        }
    }
}

impl Clipboard {
    pub fn new(display: &DisplayHandle) -> Self {
        display.create_global::<Host, Manager, _>(3, ());
        display.create_global::<Host, ToolManager, _>(1, ());
        Self {
            display: display.clone(),
            devices: vec![],
            focus: None,
            serials: VecDeque::new(),
            selection: None,
            generation: 0,
            controls: vec![],
            locked: false,
        }
    }
    pub fn event(&mut self, serial: Serial) {
        if self.serials.len() == 32 {
            self.serials.pop_front();
        }
        self.serials.push_back(serial.into());
    }
    pub fn focus(&mut self, root: Option<&WlSurface>, serial: Serial) {
        let client = root.and_then(Resource::client);
        if client != self.focus {
            self.focus = client;
            self.serials.clear();
            self.refresh();
        }
        self.event(serial);
    }
    fn refresh(&mut self) {
        self.generation += 1;
        for device in &self.devices {
            self.advertise(device);
        }
        for device in &self.controls {
            self.report(device);
        }
    }
    fn lost(&mut self, owner: &Owner) {
        if self.selection.as_ref().is_some_and(|(s, _)| s == owner) {
            self.selection = None;
            self.refresh();
        }
    }
    fn replace(&mut self, next: Option<(Owner, Vec<String>)>) {
        if let Some((old, _)) = self.selection.take() {
            old.cancelled();
        }
        self.selection = next;
        self.refresh();
    }
    /// Clipboard tools need no focus, so a lock has to close them off.
    pub fn lock(&mut self, locked: bool) {
        if self.locked != locked {
            self.locked = locked;
            self.refresh();
        }
    }
    fn report(&self, device: &Control) {
        let types = self.selection.as_ref().filter(|_| !self.locked);
        let offer = types.and_then(|(_, types)| {
            let offer = device
                .client()?
                .create_resource::<ToolOffer, _, Host>(
                    &self.display,
                    device.version(),
                    self.generation,
                )
                .ok()?;
            device.data_offer(&offer);
            for name in types {
                offer.offer(name.clone());
            }
            Some(offer)
        });
        device.selection(offer.as_ref());
    }
    fn advertise(&self, device: &Device) {
        let Some(client) = self
            .focus
            .as_ref()
            .filter(|c| device.client().as_ref() == Some(*c))
        else {
            return;
        };
        if let Some((_, types)) = &self.selection {
            if let Ok(offer) = client.create_resource::<Offer, _, Host>(
                &self.display,
                device.version(),
                self.generation,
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
        let device::Request::SetSelection { source, serial } = request else {
            return;
        };
        let c = &mut host.clipboard;
        if c.focus.as_ref() != Some(client)
            || !c.devices.contains(device)
            || !c.serials.contains(&serial)
        {
            return;
        }
        let next = if let Some(source) = source {
            let Some(mut types) = source.data::<Mutex<Types>>().and_then(|t| t.lock().ok()) else {
                return;
            };
            if types.used {
                return;
            }
            types.used = true;
            Some((
                Owner::Window(source.clone()),
                std::mem::take(&mut types.names),
            ))
        } else {
            None
        };
        c.replace(next);
    }
    fn destroyed(host: &mut Self, _: ClientId, d: &Device, _: &()) {
        host.clipboard.devices.retain(|v| v != d);
    }
}
impl Dispatch<Source, Mutex<Types>> for Host {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &Source,
        request: source::Request,
        types: &Mutex<Types>,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let source::Request::Offer { mime_type } = request
            && let Ok(mut types) = types.lock()
            && !types.used
            && !types.names.contains(&mime_type)
        {
            types.names.push(mime_type);
        }
    }
    fn destroyed(host: &mut Self, _: ClientId, source: &Source, _: &Mutex<Types>) {
        host.clipboard.lost(&Owner::Window(source.clone()));
    }
}
impl Dispatch<Offer, u64> for Host {
    fn request(
        host: &mut Self,
        client: &Client,
        _: &Offer,
        request: offer::Request,
        generation: &u64,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let c = &host.clipboard;
        if let offer::Request::Receive { mime_type, fd } = request
            && *generation == c.generation
            && c.focus.as_ref() == Some(client)
            && let Some((s, types)) = &c.selection
            && types.contains(&mime_type)
        {
            s.send(mime_type, fd.as_fd());
        }
    }
}

// ext-data-control-v1 lets tools such as wl-copy and clipboard managers work
// without a window. There is no primary selection to control.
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
                    host.clipboard.report(&device);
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
        let (source, primary) = match request {
            control::Request::SetSelection { source } => (source, false),
            control::Request::SetPrimarySelection { source } => (source, true),
            _ => return,
        };
        let next = match source {
            Some(source) => {
                let Some(mut types) = source.data::<Mutex<Types>>().and_then(|t| t.lock().ok())
                else {
                    return;
                };
                if std::mem::replace(&mut types.used, true) {
                    device.post_error(control::Error::UsedSource, "source was already used");
                    return;
                }
                let names = std::mem::take(&mut types.names);
                Some((Owner::Tool(source.clone()), names))
            }
            None => None,
        };
        if !primary && host.clipboard.controls.contains(device) {
            host.clipboard.replace(next);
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
        host.clipboard.lost(&Owner::Tool(source.clone()));
    }
}
impl Dispatch<ToolOffer, u64> for Host {
    fn request(
        host: &mut Self,
        _: &Client,
        _: &ToolOffer,
        request: tool_offer::Request,
        generation: &u64,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let c = &host.clipboard;
        if let tool_offer::Request::Receive { mime_type, fd } = request
            && !c.locked
            && *generation == c.generation
            && let Some((owner, types)) = &c.selection
            && types.contains(&mime_type)
        {
            owner.send(mime_type, fd.as_fd());
        }
    }
}
