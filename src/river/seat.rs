use super::{
    State, Window,
    protocol::{
        river_layer_shell_seat_v1::RiverLayerShellSeatV1,
        river_pointer_binding_v1::RiverPointerBindingV1,
        river_seat_v1::{Modifiers, RiverSeatV1},
        river_xkb_binding_v1::RiverXkbBindingV1,
        river_xkb_bindings_v1::RiverXkbBindingsV1,
    },
};
use std::{collections::BTreeMap, time::Instant};
use wadi::layout::WindowId;
use wayland_client::{Proxy, QueueHandle};

use crate::{config::Config, input::Key};

pub(super) struct HeldKey {
    pub binding: RiverXkbBindingV1,
    pub next: Instant,
}

impl State {
    pub(super) fn repeat_if_due(&mut self, stable_layout: bool) {
        let Some(held) = &mut self.held else {
            return;
        };
        // A new client or pointer interaction could redirect a resize or
        // move. Require a fresh press after a change of input context.
        if !stable_layout
            || self.stopping
            || !held.binding.is_alive()
            || self.seats.iter().any(|s| s.layer_focus != LayerFocus::None)
            || self.pending.iter().any(|action| !action.repeatable())
        {
            self.held = None;
            return;
        }
        // The original press already queued one action. Release or stop_repeat
        // can cancel an expired deadline before this manage_start arrives.
        if !self.pending.is_empty() {
            return;
        }
        let now = Instant::now();
        if now < held.next {
            return;
        }
        let action = held
            .binding
            .data::<Key>()
            .and_then(|key| self.config.keys.get(key));
        if let (Some(action), Some(interval)) = (
            action.filter(|a| a.repeatable()),
            self.config.repeat.interval,
        ) {
            self.pending.push_back(action.clone());
            // Skip missed ticks after a slow client configure.
            held.next = now + interval;
        } else {
            self.held = None;
        }
    }
}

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
    keys: BTreeMap<Key, RiverXkbBindingV1>,
    pub pointer: Pointer,
    pub buttons: BTreeMap<Key, RiverPointerBindingV1>,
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
            keys: BTreeMap::new(),
            pointer: Pointer::default(),
            buttons: BTreeMap::new(),
            installed: false,
            enabled: false,
        }
    }

    pub fn owns_recovery(&self, binding: &RiverXkbBindingV1) -> bool {
        self.enabled && self.keys.get(&Key::RECOVERY) == Some(binding)
    }

    pub fn refresh_bindings(&mut self) {
        self.installed = false;
    }

    // Bind the shortcut, then resolve its command in the current
    // config on press. A changed closure never requires a new protocol object.
    fn sync_bindings(
        &mut self,
        xkb: Option<&RiverXkbBindingsV1>,
        qh: &QueueHandle<State>,
        config: &Config,
    ) {
        if let Some(xkb) = xkb {
            if config.repeat.interval.is_some() && xkb.version() < 2 {
                diagnostic!("wadi: keyboard repeat requires river_xkb_bindings_v1 v2 or newer");
            }
            self.keys.retain(|key, binding| {
                let keep = *key == Key::RECOVERY || config.keys.contains_key(key);
                if !keep {
                    binding.destroy();
                }
                keep
            });
            let keys = config.keys.keys().copied().filter(|key| !key.is_swipe());
            for key in keys.chain([Key::RECOVERY]) {
                self.keys.entry(key).or_insert_with(|| {
                    let binding =
                        xkb.get_xkb_binding(&self.proxy, key.symbol, modifiers(key), qh, key);
                    if self.enabled {
                        binding.enable();
                    }
                    binding
                });
            }
        }
        let buttons = [config.mouse.move_window, config.mouse.resize];
        self.buttons.retain(|key, binding| {
            let keep = buttons.contains(&Some(*key));
            if !keep {
                binding.destroy();
            }
            keep
        });
        for key in buttons.into_iter().flatten() {
            self.buttons.entry(key).or_insert_with(|| {
                let binding = self
                    .proxy
                    .get_pointer_binding(key.symbol, modifiers(key), qh, key);
                if self.enabled {
                    binding.enable();
                }
                binding
            });
        }
        self.installed = true;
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
        if self.enabled == locked {
            for button in self.buttons.values() {
                if locked {
                    button.disable();
                } else {
                    button.enable();
                }
            }
            for key in self.keys.values() {
                if locked {
                    key.disable();
                } else {
                    key.enable();
                }
            }
            self.enabled = !locked;
        }
        if !self.installed {
            self.sync_bindings(xkb, qh, config);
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
        for key in self.keys.into_values() {
            key.destroy();
        }
        for button in self.buttons.into_values() {
            button.destroy();
        }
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
