use super::Host;
use smithay::{
    backend::{
        input::{Event as _, InputEvent, KeyState, KeyboardKeyEvent},
        winit::WinitInput,
    },
    input::keyboard::{FilterResult, Keycode, ModifiersState, keysyms::*},
    utils::SERIAL_COUNTER,
};
use wadi::{
    desktop::{Axis, Command, Placement},
    layout::Direction,
    wm::Event,
};

enum Action {
    Policy(Event<Command, Placement>),
    Close,
    Stop,
}

#[allow(non_upper_case_globals)] // XKB key names are case-sensitive.
fn shortcut(mods: &ModifiersState, symbol: u32) -> Option<Action> {
    if !mods.logo || mods.ctrl || mods.alt || mods.iso_level3_shift || mods.iso_level5_shift {
        return None;
    }
    let event = match (symbol, mods.shift) {
        (KEY_q, false) => return Some(Action::Close),
        (KEY_Escape, true) => return Some(Action::Stop),
        (KEY_minus | KEY_equal, vertical) => Event::Command(Command::Resize(
            if vertical {
                Axis::Vertical
            } else {
                Axis::Horizontal
            },
            if symbol == KEY_minus { -64 } else { 64 },
        )),
        (KEY_space, true) => Event::Command(Command::ToggleFloating),
        (KEY_space, false) => Event::Command(Command::SwitchLayer),
        (KEY_0, false) => Event::Command(Command::ResetSize),
        (KEY_1..=KEY_9, carry) => Event::Command(Command::Workspace {
            number: symbol - KEY_1 + 1,
            carry,
        }),
        (key, shift) => {
            let direction = match key {
                KEY_h => Direction::Left,
                KEY_l => Direction::Right,
                KEY_j => Direction::Down,
                KEY_k => Direction::Up,
                _ => return None,
            };
            if shift {
                Event::Command(Command::Shift(direction))
            } else {
                Event::Navigate(direction)
            }
        }
    };
    Some(Action::Policy(event))
}

impl Host {
    pub(super) fn input(&mut self, input: InputEvent<WinitInput>) {
        if let InputEvent::Keyboard { event } = input {
            self.key(event.key_code(), event.state(), event.time_msec());
        }
    }
    pub(super) fn activate(&mut self, active: bool) {
        self.active = active;
        self.sync_focus();
        if !active {
            let keyboard = self.keyboard.clone();
            for code in keyboard.pressed_keys() {
                keyboard.input::<(), _>(
                    self,
                    code,
                    KeyState::Released,
                    SERIAL_COUNTER.next_serial(),
                    0,
                    |_, _, _| FilterResult::Forward,
                );
            }
            self.intercepted.clear();
        }
        self.dirty = true;
    }
    pub(super) fn key(&mut self, code: Keycode, state: KeyState, time: u32) {
        if !self.active {
            return;
        }
        let keyboard = self.keyboard.clone();
        let action = keyboard.input(
            self,
            code,
            state,
            SERIAL_COUNTER.next_serial(),
            time,
            |host, mods, handle| {
                if state == KeyState::Released {
                    if let Some(i) = host.intercepted.iter().position(|k| *k == code) {
                        host.intercepted.swap_remove(i);
                        return FilterResult::Intercept(None);
                    }
                } else if host.managed
                    && let Some(symbol) = handle.raw_latin_sym_or_raw_current_sym()
                    && let Some(action) = shortcut(mods, symbol.raw())
                {
                    host.intercepted.push(code);
                    return FilterResult::Intercept(Some(action));
                }
                FilterResult::Forward
            },
        );
        match action.flatten() {
            Some(Action::Policy(event)) => self.dispatch(event),
            Some(Action::Close) => {
                if let Some(root) = keyboard.current_focus()
                    && let Some(view) = self.mapped.values().find(|v| v.top.wl_surface() == &root)
                {
                    view.top.send_close();
                }
            }
            Some(Action::Stop) => self.stop_manager(),
            None => {}
        }
    }
}
