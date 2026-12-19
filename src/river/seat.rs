use super::{
    State, Window,
    protocol::{
        river_layer_shell_seat_v1::RiverLayerShellSeatV1,
        river_seat_v1::{Modifiers, RiverSeatV1},
        river_xkb_binding_v1::RiverXkbBindingV1,
        river_xkb_bindings_v1::RiverXkbBindingsV1,
    },
};
use wadi::layout::{Direction, WindowId};
use wayland_client::{Proxy, QueueHandle};

#[derive(Clone, Debug)]
pub(super) enum Action {
    Focus(WindowId),
    Navigate(Direction),
    Shift(Direction),
    Stack,
    Split,
    Close,
    Stop,
    Spawn(Vec<String>),
}

pub(super) fn defaults() -> Vec<(u32, Modifiers, Action)> {
    use Direction::*;
    use xkeysym::key;
    let logo = Modifiers::Mod4;
    let shift = logo | Modifiers::Shift;
    let mut keys = vec![
        (key::Return, logo, Action::Spawn(vec!["foot".into()])),
        (key::q, logo, Action::Close),
        (key::Escape, shift, Action::Stop),
        (key::comma, logo, Action::Stack),
        (key::period, logo, Action::Split),
    ];
    for (key, dir) in [
        (key::h, Left),
        (key::l, Right),
        (key::k, Up),
        (key::j, Down),
    ] {
        keys.push((key, logo, Action::Navigate(dir)));
        keys.push((key, shift, Action::Shift(dir)));
    }
    keys
}

#[derive(Default, PartialEq)]
pub(super) enum LayerFocus {
    #[default]
    None,
    Exclusive,
    NonExclusive,
}

pub(super) struct Seat {
    pub proxy: RiverSeatV1,
    pub layer: Option<RiverLayerShellSeatV1>,
    pub layer_focus: LayerFocus,
    pub focused: Option<WindowId>,
    keys: Vec<RiverXkbBindingV1>,
    enabled: bool,
}

impl Seat {
    pub fn new(proxy: RiverSeatV1, layer: Option<RiverLayerShellSeatV1>) -> Self {
        Self {
            proxy,
            layer,
            layer_focus: LayerFocus::None,
            focused: None,
            keys: vec![],
            enabled: false,
        }
    }

    pub fn manage(
        &mut self,
        xkb: Option<&RiverXkbBindingsV1>,
        qh: &QueueHandle<State>,
        locked: bool,
        target: Option<&Window>,
        changed: bool,
    ) {
        if self.keys.is_empty()
            && let Some(xkb) = xkb
        {
            for (key, mods, action) in defaults() {
                self.keys
                    .push(xkb.get_xkb_binding(&self.proxy, key, mods, qh, action));
            }
        }
        if self.enabled == locked {
            for key in &self.keys {
                if locked {
                    key.disable();
                } else {
                    key.enable();
                }
            }
            self.enabled = !locked;
        }
        if locked
            || self.layer_focus == LayerFocus::Exclusive
            || (self.layer_focus == LayerFocus::NonExclusive && !changed)
        {
            return;
        }
        let id = target.and_then(|w| w.proxy.data::<WindowId>()).copied();
        if self.focused != id {
            if let Some(window) = target {
                self.proxy.focus_window(&window.proxy);
            } else {
                self.proxy.clear_focus();
            }
            self.focused = id;
        }
    }

    pub fn destroy(self) {
        for key in self.keys {
            key.destroy();
        }
        if let Some(layer) = self.layer {
            layer.destroy();
        }
        self.proxy.destroy();
    }
}
