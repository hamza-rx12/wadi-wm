//! Apply ordered commands only during a management transaction.
use super::{Action, State};
use wadi_engine::Event;

impl State {
    pub(super) fn apply_actions(&mut self) {
        // The shortcut belongs to the last keyboard target. An intervening
        // close, new dialog or focus change must never redirect it.
        let mut close_target = self.seats.iter().find_map(|seat| seat.focused);

        while let Some(action) = self.pending.pop_front() {
            if self.locked || self.stopping || self.engine.failed() {
                self.pending.clear();
                break;
            }
            if self.trace {
                match &action {
                    Action::Scroll(command) => diagnostic!("action {command:?}"),
                    Action::Spawn(_) => diagnostic!("action Spawn"),
                    _ => diagnostic!("action {action:?}"),
                }
            }
            match action {
                Action::Focus(id) => {
                    close_target = close_target.filter(|target| *target == id);
                    self.input(Event::Focus(id))
                }
                Action::Navigate(dir) => self.input(Event::Navigate(dir)),
                Action::Scroll(command) => {
                    self.input(Event::Command(crate::active::Action::Scroll(command)))
                }
                Action::Lua(c) => self.input(Event::Command(crate::active::Action::Lua(c))),
                Action::Float(c) => self.input(Event::Command(crate::active::Action::Float(c))),
                Action::Fullscreen => {
                    self.fullscreen = if self.fullscreen.is_none() {
                        self.engine.selected()
                    } else {
                        None
                    };
                    self.refresh = true;
                }
                Action::Close => {
                    if let Some(id) = close_target.take()
                        && self.engine.selected() == Some(id)
                        && let Some(window) = self.windows.get(&id)
                    {
                        window.proxy.close();
                    } else if self.trace {
                        diagnostic!("ignored close without a stable keyboard target");
                    }
                }
                Action::Reload => {
                    self.reload = true;
                }
                Action::Setup(name) => {
                    self.reload = true;
                    self.switch = Some(name);
                }
                Action::Callback(i) => match self.config.callback(i) {
                    Ok(actions)
                        if actions.iter().all(|action| match action {
                            Action::Scroll(_) => {
                                matches!(self.engine, crate::active::Active::Native(_))
                            }
                            Action::Lua(_) => matches!(self.engine, crate::active::Active::Lua(_)),
                            Action::Float(_) => self.config.floating.is_some(),
                            _ => true,
                        }) =>
                    {
                        for command in actions.into_iter().rev() {
                            self.pending.push_front(command);
                        }
                    }
                    Ok(_) => diagnostic!(
                        "wadi: callback requested an action unsupported by the selected policy"
                    ),
                    Err(e) => diagnostic!("wadi: callback failed: {e}"),
                },
                Action::Spawn(argv) => {
                    self.launches.push(argv);
                }
                Action::Lock | Action::DisplaysOff => {
                    diagnostic!("wadi: lock and displays_off need Wadi's own compositor");
                }
                Action::Stop => {
                    self.stopping = true;
                }
            };
        }
    }
}
