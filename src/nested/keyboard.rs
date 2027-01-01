use super::{Host, popup::Owner};
use crate::{
    input::Key,
    wm::{Binding, Input, Shortcut},
};
use smithay::{
    backend::input::KeyState,
    input::keyboard::{
        FilterResult, KeyboardTarget, Keycode, KeysymHandle, ModifiersState, XkbConfig,
    },
    utils::SERIAL_COUNTER,
};
use std::time::{Duration, Instant};

pub(super) struct Deferred {
    sequence: u64,
    delivery: Delivery,
}
enum Delivery {
    Key(Keycode, KeyState, u32, ModifiersState),
    Close,
}
#[cfg(feature = "direct-input")]
const LEAVE: Key = Key {
    ctrl: false,
    ..Key::RECOVERY
};

enum Action {
    Binding(Binding),
    Recover,
    Leave,
    /// An app has a drag going, which Escape ends without a drop.
    CancelDrag,
}
/// The one shortcut that repeats while its key stays down.
pub(super) struct Held {
    code: Keycode,
    shortcut: Shortcut,
    next: Instant,
    /// The program of the last press or repeat.
    child: Option<u32>,
}
fn chord(mods: &ModifiersState, handle: &KeysymHandle<'_>) -> Option<Key> {
    if mods.iso_level3_shift || mods.iso_level5_shift {
        return None;
    }
    Some(Key {
        symbol: handle.raw_latin_sym_or_raw_current_sym()?.raw(),
        logo: mods.logo,
        shift: mods.shift,
        ctrl: mods.ctrl,
        alt: mods.alt,
    })
}

impl Host {
    pub(super) fn activate(&mut self, active: bool) {
        self.active = active;
        // Coming back to this console counts as being here.
        self.idle.touched |= active;
        self.sync_focus();
        if !active {
            self.deferred.clear();
            self.held = None;
            self.swipe = None;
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
            if state == KeyState::Pressed {
                self.away.retry();
            }
            let before = keyboard.modifier_state();
            let binding = keyboard.input::<Option<Binding>, _>(
                self,
                code,
                state,
                SERIAL_COUNTER.next_serial(),
                time,
                |host, mods, handle| {
                    let held = host.intercepted.iter().position(|k| *k == code);
                    if state == KeyState::Released
                        && let Some(i) = held
                    {
                        host.intercepted.swap_remove(i);
                        FilterResult::Intercept(None)
                    } else if host.console_key(code, state, &handle) {
                        FilterResult::Intercept(None)
                    } else if state == KeyState::Pressed
                        && let Some(key) = chord(mods, &handle)
                        && let Some(binding) = host.engine.keys.get(&key)
                        && binding.locked
                        && matches!(
                            binding.shortcut,
                            Shortcut::Program(_) | Shortcut::DisplaysOff
                        )
                    {
                        host.intercepted.push(code);
                        FilterResult::Intercept(Some(binding.clone()))
                    } else {
                        FilterResult::Forward
                    }
                },
            );
            self.end_hold(code, state, before != keyboard.modifier_state());
            if let Some(binding) = binding.flatten() {
                self.press(code, binding);
            }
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
                } else if let Some(key) = chord(mods, &handle) {
                    use smithay::input::keyboard::keysyms;
                    let action = if key == Key::RECOVERY {
                        Some(Action::Recover)
                    } else if host.leaves(&key) {
                        Some(Action::Leave)
                    } else if let Some(binding) = host.engine.keys.get(&key) {
                        Some(Action::Binding(binding.clone()))
                    } else {
                        let escape = key.symbol == keysyms::KEY_Escape && host.clipboard.dragging();
                        escape.then_some(Action::CancelDrag)
                    };
                    if action.is_some() {
                        host.intercepted.push(code);
                        return FilterResult::Intercept(action);
                    }
                }
                FilterResult::Forward
            });
        self.end_hold(code, state, changed);
        if changed {
            self.clipboard.drag_keys(&keyboard.modifier_state());
            self.drag_cursor();
        }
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
            Some(Action::Binding(binding)) => self.press(code, binding),
            Some(Action::Recover) => {
                self.engine.recovery_requested();
                // The user wants the defaults, not what was saved before.
                self.watch.forget();
                self.replace_manager(super::wm::Restart::Defaults);
            }
            Some(Action::Leave) => self.stop_asked(),
            Some(Action::CancelDrag) => self.cancel_drag(),
            None => {}
        }
    }

    /// The default way out, while no window manager is left to define keys.
    #[cfg(feature = "direct-input")]
    fn leaves(&self, key: &Key) -> bool {
        self.owns_console && self.management == super::Management::Stopped && *key == LEAVE
    }
    #[cfg(not(feature = "direct-input"))]
    fn leaves(&self, _: &Key) -> bool {
        false
    }

    fn press(&mut self, code: Keycode, binding: Binding) {
        if binding.repeating {
            self.held = Some(Held {
                code,
                shortcut: binding.shortcut.clone(),
                next: Instant::now() + self.engine.repeat.0,
                child: None,
            });
        }
        let child = self.run_shortcut(&binding.shortcut);
        if let Some(held) = &mut self.held {
            held.child = child;
        }
    }

    /// Returns the program it started, if any.
    pub(super) fn run_shortcut(&mut self, shortcut: &Shortcut) -> Option<u32> {
        match shortcut {
            Shortcut::Policy(index) => self.dispatch(Input::Binding(*index)),
            Shortcut::Program(argv) => return self.start_asked(argv),
            Shortcut::Close => {
                if self.engine.busy() {
                    self.defer(Delivery::Close)
                } else {
                    self.close_focused()
                }
            }
            Shortcut::Stop => self.stop_asked(),
            Shortcut::Lock => self.lock_screen(),
            Shortcut::DisplaysOff => self.displays_off(),
        }
        None
    }

    /// Any other press or a change of modifiers ends a hold. Releasing an
    /// unrelated key does not, so fast typing keeps working.
    fn end_hold(&mut self, code: Keycode, state: KeyState, modifiers: bool) {
        if state == KeyState::Pressed
            || modifiers
            || self.held.as_ref().is_some_and(|held| held.code == code)
        {
            self.held = None;
        }
    }

    pub(super) fn release_policy_hold(&mut self) {
        self.held
            .take_if(|held| matches!(held.shortcut, Shortcut::Policy(_)));
    }

    pub(super) fn hold_timeout(&self) -> Option<Duration> {
        let held = self.held.as_ref()?;
        Some(held.next.saturating_duration_since(Instant::now()))
    }

    pub(super) fn repeat_held(&mut self) {
        let now = Instant::now();
        let Some(held) = self.held.as_mut().filter(|held| held.next <= now) else {
            return;
        };
        // Skip missed ticks. A slow program or worker must not build a queue.
        held.next = now + self.engine.repeat.1;
        let waiting = match held.shortcut {
            Shortcut::Program(_) => held.child.is_some_and(|id| self.children.running(id)),
            _ => self.engine.busy(),
        };
        if !waiting {
            let shortcut = held.shortcut.clone();
            let child = self.run_shortcut(&shortcut);
            if let Some(held) = &mut self.held {
                held.child = child;
            }
        }
    }

    fn forward_key(&mut self, code: Keycode, state: KeyState, time: u32, changed: bool) {
        let serial = SERIAL_COUNTER.next_serial();
        // A modifier alone asks for nothing. It is often part of a shortcut.
        self.clipboard.key(serial, !changed);
        let menu = || Some(self.popups.panel_menu()?.owner.clone());
        let panel = || self.panels.focus().map(Owner::Panel);
        let window = || self.engine.decisions().focus().map(Owner::Window);
        if state == KeyState::Pressed
            && self.keyboard.current_focus().is_some()
            && let Some(owner) = menu().or_else(panel).or_else(window)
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
        // This arrives with every new configuration.
        self.held = None;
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
