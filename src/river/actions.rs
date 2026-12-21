//! Apply ordered commands only during a management transaction.
use super::{Action, State};
use wadi::{desktop::Command, wm::Output};

impl State {
    pub(super) fn apply_actions(&mut self) {
        // The shortcut belongs to the last keyboard target. An intervening
        // close, new dialog or focus change must never redirect it.
        let mut close_target = self.seats.iter().find_map(|seat| seat.focused);

        while let Some(action) = self.pending.pop_front() {
            if self.locked || self.stopping {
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
            self.dirty |= match action {
                Action::Focus(id) => {
                    close_target = close_target.filter(|target| *target == id);
                    self.desktop.focus(id)
                }
                Action::Navigate(dir) => self.desktop.navigate(dir),
                Action::Scroll(Command::ToggleFloating) if self.drag.is_some() => false,
                Action::Scroll(command) => {
                    let cached = if self.dirty {
                        None
                    } else {
                        self.desktop
                            .focused()
                            .and_then(|id| self.windows.get(&id)?.slot)
                    };
                    self.desktop.command(
                        command,
                        self.config.layout,
                        &self.config.column_widths,
                        self.outputs.iter().map(|o| Output {
                            id: o.key,
                            area: o.area,
                            usable: o.work_area(),
                        }),
                        |id| self.hints.get(&id).copied().unwrap_or_default(),
                        cached,
                    )
                }
                Action::Fullscreen => {
                    self.fullscreen = if self.fullscreen.is_none() {
                        self.desktop.focused()
                    } else {
                        None
                    };
                    true
                }
                Action::Close => {
                    if let Some(id) = close_target.take()
                        && self.desktop.focused() == Some(id)
                        && let Some(window) = self.windows.get(&id)
                    {
                        window.proxy.close();
                    } else if self.trace {
                        diagnostic!("ignored close without a stable keyboard target");
                    }
                    false
                }
                Action::Reload => {
                    self.reload = true;
                    false
                }
                Action::Callback(i) => {
                    match self.config.callback(i) {
                        Ok(actions) => {
                            for command in actions.into_iter().rev() {
                                self.pending.push_front(command);
                            }
                        }
                        Err(e) => diagnostic!("wadi: callback failed: {e}"),
                    }
                    false
                }
                Action::Spawn(argv) => {
                    self.launches.push(argv);
                    false
                }
                Action::Stop => {
                    self.stopping = true;
                    false
                }
            };
        }
    }
}
