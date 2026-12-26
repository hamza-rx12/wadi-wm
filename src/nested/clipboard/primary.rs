//! primary-selection-unstable-v1. It follows the rules of the clipboard.
use super::{Kind, Owner, Types};
use crate::Host;
use smithay::reexports::{
    wayland_protocols::wp::primary_selection::zv1::server::{
        zwp_primary_selection_device_manager_v1::{
            self as manager, ZwpPrimarySelectionDeviceManagerV1 as Manager,
        },
        zwp_primary_selection_device_v1 as device, zwp_primary_selection_offer_v1 as offer,
        zwp_primary_selection_source_v1 as source,
    },
    wayland_server::{
        Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, backend::ClientId,
    },
};
use std::{os::fd::AsFd, sync::Mutex};

pub(super) use device::ZwpPrimarySelectionDeviceV1 as Device;
use offer::ZwpPrimarySelectionOfferV1 as Offer;
pub(super) use source::ZwpPrimarySelectionSourceV1 as Source;

pub(super) fn create(display: &DisplayHandle) {
    display.create_global::<Host, Manager, _>(1, ());
}

impl super::Clipboard {
    fn pastes(&self, client: &Client) -> bool {
        self.focus.as_ref() == Some(client)
            || (self.clicked.as_ref()).is_some_and(|c| c.pastes && c.client == *client)
    }
    pub(super) fn advertise_primary(&self, device: &Device) {
        let Some(client) = device.client().filter(|c| self.pastes(c)) else {
            return;
        };
        let slot = &self.slots[Kind::Primary as usize];
        let Some((_, types)) = &slot.selection else {
            device.selection(None);
            return;
        };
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
            manager::Request::CreateSource { id } => {
                init.init(id, Mutex::new(Types::default()));
            }
            manager::Request::GetDevice { id, seat } => {
                let device = init.init(id, ());
                if host.seat.owns(&seat) {
                    host.clipboard.advertise_primary(&device);
                    host.clipboard.primaries.push(device);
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
        if !c.recent(&client.id(), serial) || !c.primaries.contains(device) {
            return;
        }
        let next = match source {
            Some(source) => {
                let Some(names) = source.data().and_then(Types::take) else {
                    return;
                };
                Some((Owner::Primary(source), names))
            }
            None => None,
        };
        c.replace(Kind::Primary, next);
    }
    fn destroyed(host: &mut Self, _: ClientId, device: &Device, _: &()) {
        host.clipboard.primaries.retain(|d| d != device);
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
        if let source::Request::Offer { mime_type } = request {
            Types::add(types, mime_type);
        }
    }
    fn destroyed(host: &mut Self, _: ClientId, source: &Source, _: &Mutex<Types>) {
        host.clipboard
            .lost(Kind::Primary, &Owner::Primary(source.clone()));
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
            && c.pastes(client)
            && let Some(owner) = c.find(Kind::Primary, *generation, &mime_type)
        {
            owner.send(mime_type, fd.as_fd());
        }
    }
}
