//! Single-seat core selection. Payload bytes flow directly between clients.
//! Smithay 0.7.1's default SetSelection ignores the serial, and its offer
//! object doesn't recheck focus on Receive. Keep both checks together here.
use super::Host;
use smithay::{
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
    selection: Option<(Source, Vec<String>)>,
    generation: u64,
}

impl Clipboard {
    pub fn new(display: &DisplayHandle) -> Self {
        display.create_global::<Host, Manager, _>(3, ());
        Self {
            display: display.clone(),
            devices: vec![],
            focus: None,
            serials: VecDeque::new(),
            selection: None,
            generation: 0,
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
            Some((source.clone(), std::mem::take(&mut types.names)))
        } else {
            None
        };
        if let Some((old, _)) = c.selection.take() {
            old.cancelled();
        }
        c.selection = next;
        c.refresh();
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
        let c = &mut host.clipboard;
        if c.selection.as_ref().is_some_and(|(s, _)| s == source) {
            c.selection = None;
            c.refresh();
        }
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
