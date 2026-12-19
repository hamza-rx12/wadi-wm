use super::{
    State, Window,
    pointer::Kind,
    protocol::{
        river_layer_shell_seat_v1::RiverLayerShellSeatV1,
        river_seat_v1::{Modifiers, RiverSeatV1},
        river_xkb_binding_v1::RiverXkbBindingV1,
        river_xkb_bindings_v1::RiverXkbBindingsV1,
    },
    protocol::{river_pointer_binding_v1::RiverPointerBindingV1, river_window_v1::Edges},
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

#[derive(Debug, Default, PartialEq)]
pub(super) enum LayerFocus {
    #[default]
    None,
    Exclusive,
    NonExclusive,
}

/// Keyboard scrolling can bring a different window under a stationary
/// pointer. Focus follows only an entry accompanied by a coordinate change.
#[derive(Default)]
pub(super) struct Pointer {
    pub hovered: Option<WindowId>,
    position: Option<(i32, i32)>,
    moved: bool,
    entered: bool,
}

impl Pointer {
    pub fn enter(&mut self, id: Option<WindowId>) {
        self.hovered = id;
        self.entered = id.is_some();
    }

    pub fn position(&mut self, x: i32, y: i32) {
        self.moved = self
            .position
            .replace((x, y))
            .is_some_and(|old| old != (x, y));
    }

    pub fn take_entry(&mut self) -> Option<WindowId> {
        let moved = std::mem::take(&mut self.moved);
        let entered = std::mem::take(&mut self.entered);
        self.hovered.filter(|_| moved && entered)
    }
}

pub(super) struct Seat {
    pub proxy: RiverSeatV1,
    pub layer: Option<RiverLayerShellSeatV1>,
    pub layer_focus: LayerFocus,
    pub focused: Option<WindowId>,
    keys: Vec<RiverXkbBindingV1>,
    pub pointer: Pointer,
    pub buttons: Vec<RiverPointerBindingV1>,
    installed: bool,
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
            pointer: Pointer::default(),
            buttons: vec![],
            installed: false,
            enabled: false,
        }
    }

    pub fn clear_bindings(&mut self) {
        for key in self.keys.drain(..) {
            key.destroy();
        }
        for button in self.buttons.drain(..) {
            button.destroy();
        }
        self.installed = false;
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
        if !self.installed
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
        if !self.installed {
            for (binding, kind) in [
                (config.mouse.move_window, Kind::Move),
                (
                    config.mouse.resize,
                    Kind::Resize(Edges::Bottom | Edges::Right),
                ),
            ] {
                if let Some(key) = binding {
                    self.buttons.push(self.proxy.get_pointer_binding(
                        key.symbol,
                        modifiers(key),
                        qh,
                        kind,
                    ));
                }
            }
            self.installed = true;
        }
        if self.enabled == locked {
            for button in &self.buttons {
                if locked {
                    button.disable();
                } else {
                    button.enable();
                }
            }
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

    pub fn destroy(mut self) {
        self.clear_bindings();
        if let Some(layer) = self.layer {
            layer.destroy();
        }
        self.proxy.destroy();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_geometry_under_a_still_pointer_preserves_keyboard_focus() {
        let mut pointer = Pointer::default();
        pointer.enter(Some(WindowId(1)));
        pointer.position(40, 20);
        assert_eq!(pointer.take_entry(), None);
        pointer.position(50, 20);
        assert_eq!(pointer.take_entry(), None);
        pointer.enter(Some(WindowId(2)));
        assert_eq!(pointer.take_entry(), None);
        pointer.enter(Some(WindowId(1)));
        pointer.position(80, 20);
        assert_eq!(pointer.take_entry(), Some(WindowId(1)));
        assert_eq!(pointer.take_entry(), None);
        pointer.enter(Some(WindowId(2)));
        pointer.position(80, 20);
        assert_eq!(pointer.take_entry(), None);
    }
}
