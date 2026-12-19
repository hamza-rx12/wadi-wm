use super::{
    State, Window,
    protocol::{
        river_layer_shell_seat_v1::RiverLayerShellSeatV1,
        river_seat_v1::{Modifiers, RiverSeatV1},
        river_xkb_binding_v1::RiverXkbBindingV1,
        river_xkb_bindings_v1::RiverXkbBindingsV1,
    },
};
use wadi::layout::WindowId;
use wayland_client::{Proxy, QueueHandle};

use crate::{config::Config, input::Key};

fn modifiers(key: Key) -> Modifiers {
    let mut mods = Modifiers::empty();
    mods.set(Modifiers::Mod4, key.logo);
    mods.set(Modifiers::Mod1, key.alt);
    mods.set(Modifiers::Ctrl, key.ctrl);
    mods.set(Modifiers::Shift, key.shift);
    mods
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

    pub fn clear_bindings(&mut self) {
        for key in self.keys.drain(..) {
            key.destroy();
        }
        self.enabled = false;
    }

    pub fn manage(
        &mut self,
        xkb: Option<&RiverXkbBindingsV1>,
        qh: &QueueHandle<State>,
        config: &Config,
        locked: bool,
        target: Option<&Window>,
        changed: bool,
    ) {
        if self.keys.is_empty()
            && let Some(xkb) = xkb
        {
            for (&key, action) in &config.keys {
                self.keys.push(xkb.get_xkb_binding(
                    &self.proxy,
                    key.symbol,
                    modifiers(key),
                    qh,
                    action.clone(),
                ));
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
