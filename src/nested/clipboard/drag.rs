//! Drag and drop between apps. The app that owns the drag has a source, and the
//! app below the pointer gets offers for it, as with the clipboard.
//!
//! Smithay 0.7.1's grab drops the data also when a drag is cancelled, and keeps
//! going after the source died. Here only a released button can drop.
use super::{Clipboard, Types};
use crate::Host;
use smithay::{
    input::{
        keyboard::ModifiersState,
        pointer::{CursorIcon, CursorImageStatus},
    },
    reexports::wayland_server::{
        Client, DataInit, Dispatch, DisplayHandle, Resource, WEnum,
        backend::ClientId,
        protocol::{
            wl_data_device::{self as device, WlDataDevice as Device},
            wl_data_device_manager::DndAction,
            wl_data_offer::{self as offer, WlDataOffer as Offer},
            wl_data_source::{self as source, WlDataSource as Source},
            wl_surface::WlSurface,
        },
    },
    utils::{Logical, Point, SERIAL_COUNTER, Serial},
    wayland::compositor::{get_role, give_role},
};
use std::{os::fd::AsFd, sync::Mutex};

pub(crate) const ICON_ROLE: &str = "dnd_icon";
/// Older objects know no actions. They copy, and nobody tells them of an end.
const ACTIONS: u32 = 3;

/// What two apps agreed on for one visit of the pointer.
struct Deal {
    id: u64,
    source: Source,
    types: Vec<String>,
    /// One for each data device of the app. Any of them can answer.
    offers: Vec<Offer>,
    offered: DndAction,
    wanted: DndAction,
    preferred: DndAction,
    accepted: bool,
    /// The app said yes or no, so that the cursor does not flicker before.
    answered: bool,
    /// As both sides last heard it.
    action: DndAction,
    /// The app shows a menu after the drop, and then names the action.
    asks: bool,
}

struct Target {
    surface: WlSurface,
    devices: Vec<Device>,
    at: Point<f64, Logical>,
    deal: Option<Deal>,
}

struct Drag {
    client: Client,
    origin: WlSurface,
    /// Without one, the app only tracks the pointer over its own surfaces.
    source: Option<(Source, DndAction)>,
    button: u32,
    target: Option<Target>,
}

#[derive(Default)]
pub(super) struct Drags {
    current: Option<Drag>,
    /// The target may still be reading, also while another drag runs.
    dropped: Vec<Deal>,
    last: u64,
}

fn choose(
    offered: DndAction,
    wanted: DndAction,
    preferred: DndAction,
    mods: &ModifiersState,
) -> DndAction {
    let asked = match (mods.shift, mods.ctrl) {
        (true, false) => DndAction::Move,
        (false, true) => DndAction::Copy,
        _ => DndAction::empty(),
    };
    [
        asked,
        preferred,
        DndAction::Copy,
        DndAction::Move,
        DndAction::Ask,
    ]
    .into_iter()
    .find(|a| !a.is_empty() && (offered & wanted).contains(*a))
    .unwrap_or(DndAction::empty())
}

fn cancelled(source: &Source) {
    // An older source hears this only when the clipboard has another one.
    if source.version() >= ACTIONS {
        source.cancelled();
    }
}

impl Deal {
    fn drops(&self) -> bool {
        let modern = self.offers.iter().any(|o| o.version() >= ACTIONS);
        (self.accepted || !modern) && !self.action.is_empty()
    }
    fn settle(&mut self, mods: &ModifiersState) {
        let action = choose(self.offered, self.wanted, self.preferred, mods);
        if action == self.action {
            return;
        }
        self.action = action;
        for offer in self.offers.iter().filter(|o| o.version() >= ACTIONS) {
            offer.action(action);
        }
        if self.source.version() >= ACTIONS {
            self.source.action(action);
        }
    }
    fn finish(&self) {
        if self.source.version() < ACTIONS {
            return;
        }
        if self.asks {
            self.source.action(self.action);
        }
        self.source.dnd_finished();
    }
}

impl Target {
    fn leave(self) {
        for device in self.devices.iter().filter(|d| d.is_alive()) {
            device.leave();
        }
        if let Some(deal) = self.deal
            && deal.source.is_alive()
        {
            if deal.accepted {
                deal.source.target(None);
            }
            if !deal.action.is_empty() && deal.source.version() >= ACTIONS {
                deal.source.action(DndAction::empty());
            }
        }
    }
}

impl Clipboard {
    pub fn dragging(&self) -> bool {
        self.drags.current.is_some()
    }
    pub fn drag_button(&self) -> Option<u32> {
        self.drags.current.as_ref().map(|d| d.button)
    }

    /// The pointer moved, or something else is below it now.
    pub fn drag_to(
        &mut self,
        focus: Option<(WlSurface, Point<f64, Logical>)>,
        time: u32,
        mods: &ModifiersState,
    ) {
        let Some(drag) = &mut self.drags.current else {
            return;
        };
        let focus = focus.filter(|(surface, _)| {
            drag.source.is_some() || surface.client().as_ref() == Some(&drag.client)
        });
        if let (Some(target), Some((surface, at))) = (&mut drag.target, &focus)
            && target.surface == *surface
        {
            if target.at != *at {
                target.at = *at;
                for device in target.devices.iter().filter(|d| d.is_alive()) {
                    device.motion(time, at.x, at.y);
                }
            }
            return;
        }
        if let Some(target) = drag.target.take() {
            target.leave();
        }
        let Some((surface, at)) = focus else {
            return;
        };
        let Some(client) = surface.client() else {
            return;
        };
        let devices: Vec<Device> = (self.devices.iter())
            .filter(|d| d.client().as_ref() == Some(&client))
            .cloned()
            .collect();
        let mut deal = drag.source.as_ref().map(|(source, offered)| {
            self.drags.last += 1;
            Deal {
                id: self.drags.last,
                source: source.clone(),
                types: source.data().map(Types::names).unwrap_or_default(),
                offers: Vec::new(),
                offered: *offered,
                wanted: DndAction::empty(),
                preferred: DndAction::empty(),
                accepted: false,
                answered: false,
                action: DndAction::empty(),
                asks: false,
            }
        });
        let serial = SERIAL_COUNTER.next_serial().into();
        for device in &devices {
            let offer = deal.as_mut().and_then(|deal| {
                let offer = client
                    .create_resource::<Offer, DealId, Host>(
                        &self.display,
                        device.version(),
                        DealId(deal.id, device.version()),
                    )
                    .ok()?;
                device.data_offer(&offer);
                for name in deal.types.iter() {
                    offer.offer(name.clone());
                }
                if offer.version() >= ACTIONS {
                    offer.source_actions(deal.offered);
                } else {
                    deal.wanted = DndAction::Copy;
                }
                deal.offers.push(offer.clone());
                Some(offer)
            });
            if deal.is_none() || offer.is_some() {
                device.enter(serial, &surface, at.x, at.y, offer.as_ref());
            }
        }
        if let Some(deal) = &mut deal {
            deal.settle(mods);
        }
        drag.target = Some(Target {
            surface,
            devices,
            at,
            deal,
        });
    }

    pub fn drag_keys(&mut self, mods: &ModifiersState) {
        if let Some(deal) = self.live() {
            deal.settle(mods);
        }
    }

    /// The deal with the app below the pointer.
    fn live(&mut self) -> Option<&mut Deal> {
        let target = self.drags.current.as_mut()?.target.as_mut()?;
        target.deal.as_mut()
    }
    /// An offer is worth nothing once the pointer left without a drop.
    fn deal(&mut self, id: u64) -> Option<(&mut Deal, bool)> {
        let target = self.drags.current.as_mut().and_then(|d| d.target.as_mut());
        if let Some(deal) = target.and_then(|t| t.deal.as_mut())
            && deal.id == id
        {
            return Some((deal, false));
        }
        let deal = self.drags.dropped.iter_mut().find(|d| d.id == id)?;
        Some((deal, true))
    }

    /// What the cursor should tell about the place below it.
    fn drag_shape(&self) -> CursorIcon {
        let target = self.drags.current.as_ref().and_then(|d| d.target.as_ref());
        match target.and_then(|t| t.deal.as_ref()) {
            Some(deal) if deal.answered && !deal.drops() => CursorIcon::NoDrop,
            Some(deal) if deal.drops() && deal.action == DndAction::Copy => CursorIcon::Copy,
            _ => CursorIcon::Grabbing,
        }
    }

    fn drop_drag(&mut self) {
        let Some(drag) = self.drags.current.take() else {
            return;
        };
        let source = drag.source.map(|(source, ..)| source);
        match (drag.target, source) {
            (Some(mut target), source) if target.deal.as_ref().is_none_or(Deal::drops) => {
                for device in target.devices.iter().filter(|d| d.is_alive()) {
                    device.drop();
                }
                if let Some(source) = source.filter(|s| s.version() >= ACTIONS) {
                    source.dnd_drop_performed();
                }
                // Without its deal, leaving does not take the answer back.
                let deal = target.deal.take();
                target.leave();
                if let Some(mut deal) = deal {
                    deal.asks = deal.action == DndAction::Ask;
                    self.drags.dropped.push(deal);
                }
            }
            (target, source) => {
                if let Some(target) = target {
                    target.leave();
                }
                if let Some(source) = source {
                    cancelled(&source);
                }
            }
        }
    }

    fn cancel_drag(&mut self) {
        if let Some(drag) = self.drags.current.take() {
            if let Some(target) = drag.target {
                target.leave();
            }
            if let Some((source, ..)) = drag.source.filter(|(s, ..)| s.is_alive()) {
                cancelled(&source);
            }
        }
    }
}

impl Host {
    /// An app continues its press as a drag. Only the press that it still holds
    /// can do that.
    pub(super) fn start_drag(
        &mut self,
        client: &Client,
        device: &Device,
        (source, origin, icon): (Option<Source>, WlSurface, Option<WlSurface>),
        serial: Serial,
    ) {
        let source = match source {
            Some(source) => {
                let Some(actions) = source.data().and_then(Types::drag) else {
                    device.post_error(device::Error::UsedSource, "source was already used");
                    return;
                };
                Some((source, actions.unwrap_or(DndAction::Copy)))
            }
            None => None,
        };
        if let Some(icon) = &icon
            && get_role(icon).is_some_and(|role| role != ICON_ROLE)
        {
            device.post_error(device::Error::Role, "the icon has another role");
            return;
        }
        let button = self
            .press_of(client, serial)
            .filter(|_| !self.clipboard.dragging() && origin.client().as_ref() == Some(client));
        let Some(button) = button else {
            if let Some((source, ..)) = source {
                cancelled(&source);
            }
            return;
        };
        if let Some(icon) = icon.filter(|i| give_role(i, ICON_ROLE).is_ok()) {
            self.set_icon(Some(icon));
        }
        self.clipboard.drags.current = Some(Drag {
            client: client.clone(),
            origin,
            source,
            button,
            target: None,
        });
        // The app gets no release for its press. Leaving tells it.
        self.take_press();
        self.drag_over();
    }

    pub(crate) fn drag_cursor(&mut self) {
        if self.clipboard.dragging() {
            self.set_cursor(CursorImageStatus::Named(self.clipboard.drag_shape()));
        }
    }

    pub(crate) fn finish_drag(&mut self) {
        self.clipboard.drop_drag();
        self.drag_ended();
    }

    /// Nothing is dropped.
    pub(crate) fn cancel_drag(&mut self) {
        if self.clipboard.dragging() {
            self.clipboard.cancel_drag();
            self.drag_ended();
        }
    }

    fn drag_ended(&mut self) {
        self.set_icon(None);
        self.set_cursor(CursorImageStatus::default_named());
        self.refresh_pointer();
    }

    pub(crate) fn forget_drag_target(&mut self, surface: &WlSurface) {
        // With a source, that one tells whether its app is still there.
        let current = self.clipboard.drags.current.as_ref();
        if current.is_some_and(|d| d.source.is_none() && d.origin == *surface) {
            return self.cancel_drag();
        }
        if let Some(drag) = &mut self.clipboard.drags.current
            && let Some(target) = drag.target.take_if(|t| t.surface == *surface)
        {
            target.leave();
            self.drag_cursor();
        }
    }

    pub(super) fn forget_source(&mut self, source: &Source) {
        let drags = &mut self.clipboard.drags;
        drags.dropped.retain(|d| d.source != *source);
        let current = drags.current.as_ref().and_then(|d| d.source.as_ref());
        if current.is_some_and(|(s, ..)| s == source) {
            self.cancel_drag();
        }
    }
}

/// Which deal an offer belongs to, and its version. A dead object has none, and
/// would pass for an old app that is done when it crashed.
pub(super) struct DealId(u64, u32);

impl Dispatch<Offer, DealId> for Host {
    fn request(
        host: &mut Self,
        _: &Client,
        offer: &Offer,
        request: offer::Request,
        id: &DealId,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let mods = host.keyboard.modifier_state();
        let known = host.clipboard.deal(id.0);
        match request {
            offer::Request::Accept { mime_type, .. } => {
                let Some((deal, _)) = known else { return };
                let name = mime_type.filter(|name| deal.types.contains(name));
                deal.accepted = name.is_some();
                deal.answered = true;
                deal.source.target(name);
            }
            offer::Request::Receive { mime_type, fd } => {
                if let Some((deal, _)) = known
                    && deal.types.contains(&mime_type)
                {
                    deal.source.send(mime_type, fd.as_fd());
                }
            }
            offer::Request::SetActions {
                dnd_actions,
                preferred_action,
            } => {
                let WEnum::Value(wanted) = dnd_actions else {
                    offer.post_error(offer::Error::InvalidActionMask, "unknown action");
                    return;
                };
                let preferred = match preferred_action {
                    WEnum::Value(a) if a.is_empty() || single(a) && wanted.contains(a) => a,
                    _ => {
                        offer.post_error(offer::Error::InvalidAction, "not one wanted action");
                        return;
                    }
                };
                match known {
                    Some((deal, false)) => {
                        deal.wanted = wanted;
                        deal.preferred = preferred;
                        deal.answered = true;
                        deal.settle(&mods);
                    }
                    // The answer of the menu. Nobody hears of it before the end.
                    Some((deal, true)) if deal.asks => {
                        let none = ModifiersState::default();
                        deal.action = choose(deal.offered, wanted, preferred, &none);
                    }
                    _ => return,
                }
            }
            offer::Request::Finish => {
                match known {
                    Some((deal, true))
                        if deal.accepted
                            && single(deal.action)
                            && deal.action != DndAction::Ask =>
                    {
                        deal.finish();
                        let drags = &mut host.clipboard.drags;
                        drags.dropped.retain(|d| d.id != id.0);
                    }
                    Some(_) => offer.post_error(offer::Error::InvalidFinish, "nothing to finish"),
                    // The other app can be gone already.
                    None => {}
                }
                return;
            }
            _ => return,
        }
        host.drag_cursor();
    }
    fn destroyed(host: &mut Self, _: ClientId, offer: &Offer, id: &DealId) {
        let mods = host.keyboard.modifier_state();
        let Some((deal, dropped)) = host.clipboard.deal(id.0) else {
            return;
        };
        deal.offers.retain(|o| o != offer);
        if !deal.offers.is_empty() {
            return;
        }
        if !dropped {
            if std::mem::take(&mut deal.accepted) {
                deal.source.target(None);
            }
            deal.wanted = DndAction::empty();
            deal.settle(&mods);
            host.drag_cursor();
        } else {
            // An older app cannot say that it is done in another way. It only
            // copies, so nothing is lost if it crashed.
            if id.1 < ACTIONS && deal.action == DndAction::Copy {
                deal.finish();
            } else {
                cancelled(&deal.source);
            }
            host.clipboard.drags.dropped.retain(|d| d.id != id.0);
        }
    }
}

fn single(action: DndAction) -> bool {
    action.bits().count_ones() == 1
}

impl Types {
    /// A source with actions is no selection.
    pub(super) fn drags(this: &Mutex<Self>) -> bool {
        this.lock().is_ok_and(|this| this.actions.is_some())
    }
    /// The actions, if nothing else used this source.
    fn drag(this: &Mutex<Self>) -> Option<Option<DndAction>> {
        let mut this = this.lock().ok()?;
        this.dragged = !std::mem::replace(&mut this.used, true);
        this.dragged.then_some(this.actions)
    }
    fn names(this: &Mutex<Self>) -> Vec<String> {
        this.lock()
            .map(|this| this.names.clone())
            .unwrap_or_default()
    }
    pub(super) fn set_actions(this: &Mutex<Self>, source: &Source, actions: WEnum<DndAction>) {
        let WEnum::Value(actions) = actions else {
            source.post_error(source::Error::InvalidActionMask, "unknown action");
            return;
        };
        if let Ok(mut this) = this.lock() {
            if this.used || this.actions.is_some() {
                source.post_error(source::Error::InvalidSource, "actions are already known");
            } else {
                this.actions = Some(actions);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_or_the_app_below_chooses_among_what_both_can_do() {
        let (none, copy, mv, ask) = (
            DndAction::empty(),
            DndAction::Copy,
            DndAction::Move,
            DndAction::Ask,
        );
        let keys = |shift, ctrl| ModifiersState {
            shift,
            ctrl,
            ..Default::default()
        };
        let plain = keys(false, false);
        assert_eq!(choose(copy | mv, copy | mv, mv, &plain), mv);
        assert_eq!(choose(copy | mv, copy | mv, none, &plain), copy);
        assert_eq!(choose(copy | mv, copy | mv, mv, &keys(false, true)), copy);
        assert_eq!(choose(copy | mv, copy | mv, copy, &keys(true, false)), mv);
        // A key cannot force what one side does not know.
        assert_eq!(choose(copy, copy | mv, none, &keys(true, false)), copy);
        assert_eq!(choose(copy | ask, copy | ask, ask, &plain), ask);
        assert_eq!(choose(copy, mv, mv, &plain), none);
        assert_eq!(choose(copy | mv, none, none, &keys(true, false)), none);
    }
}
