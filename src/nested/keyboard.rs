use super::Host;
use crate::{
    input::Key,
    wm::{Input, Shortcut},
};
use smithay::{
    backend::input::KeyState,
    input::keyboard::{
        FilterResult, KeyboardTarget, Keycode, KeysymHandle, ModifiersState, XkbConfig,
    },
    utils::SERIAL_COUNTER,
};

pub(super) struct Deferred {
    sequence: u64,
    delivery: Delivery,
}
enum Delivery {
    Key(Keycode, KeyState, u32, ModifiersState),
    Close,
}
enum Action {
    Shortcut(Shortcut),
    Recover,
}
impl Host {
    pub(super) fn activate(&mut self, active: bool) {
        self.active = active;
        self.sync_focus();
        if !active {
            self.deferred.clear();
            self.cancel_pointer();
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
        self.restore_pointer();
        self.dirty = true;
    }
    /// Ctrl+Alt+F1 to F12. The host owns these ahead of the lock screen, the
    /// WM and every binding, so a way out always works.
    #[cfg(feature = "direct-input")]
    fn console_key(&mut self, code: Keycode, state: KeyState, key: &KeysymHandle<'_>) -> bool {
        use smithay::input::keyboard::keysyms::{KEY_XF86Switch_VT_1, KEY_XF86Switch_VT_12};
        if !self.seated || state != KeyState::Pressed {
            return false;
        }
        let symbol = key.modified_sym().raw();
        if !(KEY_XF86Switch_VT_1..=KEY_XF86Switch_VT_12).contains(&symbol) {
            return false;
        }
        self.console = Some((symbol - KEY_XF86Switch_VT_1 + 1) as i32);
        self.intercepted.push(code);
        true
    }
    #[cfg(not(feature = "direct-input"))]
    fn console_key(&mut self, _: Keycode, _: KeyState, _: &KeysymHandle<'_>) -> bool {
        false
    }

    pub(super) fn key(&mut self, code: Keycode, state: KeyState, time: u32) {
        if !self.active {
            return;
        }
        let keyboard = self.keyboard.clone();
        if self.screen.is_some() {
            keyboard.input::<(), _>(
                self,
                code,
                state,
                SERIAL_COUNTER.next_serial(),
                time,
                |host, _, handle| {
                    let held = host.intercepted.iter().position(|k| *k == code);
                    if state == KeyState::Released
                        && let Some(i) = held
                    {
                        host.intercepted.swap_remove(i);
                        FilterResult::Intercept(())
                    } else if host.console_key(code, state, &handle) {
                        FilterResult::Intercept(())
                    } else {
                        FilterResult::Forward
                    }
                },
            );
            return;
        }
        let (action, changed) =
            keyboard.input_intercept(self, code, state, |host, mods, handle| {
                if host.console_key(code, state, &handle) {
                    return FilterResult::Intercept(None);
                }
                if state == KeyState::Released {
                    if let Some(i) = host.intercepted.iter().position(|k| *k == code) {
                        host.intercepted.swap_remove(i);
                        return FilterResult::Intercept(None);
                    }
                } else if !mods.iso_level3_shift
                    && !mods.iso_level5_shift
                    && let Some(symbol) = handle.raw_latin_sym_or_raw_current_sym()
                {
                    let key = Key {
                        symbol: symbol.raw(),
                        logo: mods.logo,
                        shift: mods.shift,
                        ctrl: mods.ctrl,
                        alt: mods.alt,
                    };
                    let action = if key == Key::RECOVERY {
                        Some(Action::Recover)
                    } else {
                        host.engine.keys.get(&key).copied().map(Action::Shortcut)
                    };
                    if action.is_some() {
                        host.intercepted.push(code);
                        return FilterResult::Intercept(action);
                    }
                }
                FilterResult::Forward
            });
        let action = match action {
            // Never hold back a release for a press already delivered. The
            // client might otherwise repeat indefinitely during a stalled reply.
            FilterResult::Forward if !changed && self.engine.busy() &&
                (state==KeyState::Pressed || self.deferred.iter().any(|key|
                    matches!(key.delivery,Delivery::Key(k,KeyState::Pressed,..) if k==code))) => {
                self.defer(Delivery::Key(code, state, time, keyboard.modifier_state()));
                return;
            }
            FilterResult::Forward => {
                self.forward_key(code, state, time, changed);
                return;
            }
            FilterResult::Intercept(action) => action,
        };
        match action {
            Some(Action::Shortcut(Shortcut::Policy(index))) => self.dispatch(Input::Binding(index)),
            Some(Action::Shortcut(Shortcut::Close)) => {
                if self.engine.busy() {
                    self.defer(Delivery::Close)
                } else {
                    self.close_focused()
                }
            }
            Some(Action::Shortcut(Shortcut::Stop)) => self.stop_manager(),
            Some(Action::Recover) => {
                self.engine.recovery_requested();
                self.replace_manager(super::wm::Restart::Defaults);
            }
            None => {}
        }
    }

    fn forward_key(&mut self, code: Keycode, state: KeyState, time: u32, changed: bool) {
        let serial = SERIAL_COUNTER.next_serial();
        self.clipboard.event(serial);
        if state == KeyState::Pressed
            && self.panels.focus().is_none()
            && self.keyboard.current_focus().is_some()
            && let Some(owner) = self.engine.decisions().focus()
        {
            self.popups.pressed(serial, owner);
        }
        self.keyboard
            .clone()
            .input_forward(self, code, state, serial, time, changed);
    }

    /// Settings were validated before the configuration was accepted. Smithay
    /// replays held keys into the new keymap, so their releases still match.
    /// Lock keys and the selected layout start fresh.
    pub(super) fn apply_keyboard(&mut self) {
        let Some(new) = self.engine.keyboard.take() else {
            return;
        };
        let keyboard = self.keyboard.clone();
        if !new.same_keymap(&self.settings) {
            let names = XkbConfig {
                rules: "",
                model: &new.model,
                layout: &new.layout,
                variant: &new.variant,
                options: new.options.clone(),
            };
            if keyboard.set_xkb_config(self, names).is_err() {
                diagnostic!("wadi-nested: keeping the previous keymap, the new one failed");
                return;
            }
            // Keys typed during the reload are delivered with this keymap.
            let layout = keyboard.modifier_state().serialized.layout_effective;
            for key in &mut self.deferred {
                if let Delivery::Key(.., mods) = &mut key.delivery {
                    mods.serialized.layout_effective = layout;
                }
            }
        }
        if (new.typing_rate, new.typing_delay)
            != (self.settings.typing_rate, self.settings.typing_delay)
        {
            keyboard.change_repeat_info(new.typing_rate, new.typing_delay);
        }
        self.settings = new;
    }

    fn close_focused(&self) {
        if let Some(root) = self.keyboard.current_focus()
            && let Some(view) = self.mapped.values().find(|v| v.top.wl_surface() == &root)
        {
            view.top.send_close();
        }
    }

    // A click or navigation can be followed by typing in the same wake.
    // Bind delivery to that decision, never to whichever focus replies last.
    fn defer(&mut self, delivery: Delivery) {
        if self.deferred.len() >= 128 {
            self.failed("input queue exhausted");
        } else if let Some(sequence) = self.engine.fence() {
            self.deferred.push_back(Deferred { sequence, delivery });
        }
    }
    pub(super) fn deliver_keys(&mut self) {
        if self.screen.is_some() {
            self.deferred.clear();
            return;
        }
        let Some((sequence, obsolete)) = self.engine.completed.take() else {
            return;
        };
        while let Some(next) = self.deferred.pop_front_if(|key| key.sequence <= sequence) {
            if obsolete || !self.managed() || !self.active || next.sequence != sequence {
                continue;
            }
            match next.delivery {
                Delivery::Close => self.close_focused(),
                Delivery::Key(code, state, time, mods) => {
                    let keyboard = self.keyboard.clone();
                    let current = keyboard.modifier_state();
                    let restore = keyboard.current_focus().filter(|_| current != mods);
                    if let Some(root) = &restore {
                        root.modifiers(
                            &self.seat.clone(),
                            self,
                            mods,
                            SERIAL_COUNTER.next_serial(),
                        );
                    }
                    self.forward_key(code, state, time, false);
                    if let Some(root) = restore {
                        root.modifiers(
                            &self.seat.clone(),
                            self,
                            current,
                            SERIAL_COUNTER.next_serial(),
                        );
                    }
                }
            }
        }
    }
}
