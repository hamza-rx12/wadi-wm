//! Apply ordered commands only during a management transaction.
use super::{Action, State};
use crate::input::Axis;
use wadi::{
    desktop::{OutputAction, neighboring_output},
    layout::{Direction, Size, Slot},
};

impl State {
    fn set_size(&mut self, axis: Axis, size: Size) -> bool {
        match axis {
            Axis::Horizontal => self.desktop.set_width(Some(size)),
            Axis::Vertical => self.desktop.set_height(Some(size)),
        }
    }

    // Several actions can arrive in a single Lua callback. Resolve geometry
    // against preceding edits without sending intermediate River proposals.
    fn selected_slot(&mut self) -> Option<Slot> {
        let id = self.desktop.focused()?;
        if !self.dirty {
            return self.windows.get(&id)?.slot;
        }
        let active = self.desktop.active_output()?;
        let area = self.outputs.iter().find(|o| o.key == active)?.work_area()?;
        let mut selected = None;
        self.desktop.arrange_with_hints(
            active,
            area,
            self.config.layout,
            |id| self.hints.get(&id).copied().unwrap_or_default(),
            |slot| {
                if slot.id == id {
                    selected = Some(slot);
                }
            },
        );
        selected
    }

    fn resize(&mut self, axis: Axis, delta: i32) -> bool {
        let Some(slot) = self.selected_slot() else {
            return false;
        };
        let current = match axis {
            Axis::Horizontal => slot.width,
            Axis::Vertical => slot.height,
        } + 2 * slot.border;
        self.set_size(axis, Size::Pixels(current.saturating_add(delta).max(32)))
    }

    fn shift(&mut self, dir: Direction) -> bool {
        use wadi::layout::Direction::*;
        let Some(rect) = self
            .selected_slot()
            .filter(|slot| slot.floating)
            .and_then(|s| s.local_rect())
        else {
            return self.desktop.shift(dir);
        };
        let (dx, dy) = match dir {
            Left => (-32, 0),
            Right => (32, 0),
            Up => (0, -32),
            Down => (0, 32),
        };
        self.desktop
            .set_position(rect.x.saturating_add(dx), rect.y.saturating_add(dy))
    }

    fn directional_output(&mut self, direction: Direction, action: OutputAction) -> bool {
        let active = self.desktop.active_output();
        let Some(origin) = self.outputs.iter().find(|o| Some(o.key) == active) else {
            return false;
        };
        let available = self
            .outputs
            .iter()
            .filter(|o| o.work_area().is_some())
            .map(|o| (o.key, o.area));
        neighboring_output(origin.area, direction, available)
            .is_some_and(|target| self.desktop.switch_output(target, action))
    }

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
                Action::Shift(dir) => self.shift(dir),
                Action::Stack => self.desktop.stack_left(),
                Action::Split => self.desktop.split_right(),
                Action::StackOrSplit(side) => self.desktop.stack_or_split(side),
                Action::Workspace { number, carry } => self.desktop.select(number, carry),
                Action::CycleWorkspace { forward } => self.desktop.cycle_workspace(forward),
                Action::StepWorkspace { step, carry } => self.desktop.step_workspace(step, carry),
                Action::NextOutput(action) => self.desktop.next_output(action),
                Action::DirectionalOutput(direction, action) => {
                    self.directional_output(direction, action)
                }
                Action::Resize(axis, delta) => self.resize(axis, delta),
                Action::CycleWidth { forward } => self
                    .selected_slot()
                    .and_then(|slot| {
                        slot.width_preset(self.config.layout, &self.config.column_widths, forward)
                    })
                    .is_some_and(|width| self.desktop.set_width(Some(width))),
                Action::SetSize(axis, size) => self.set_size(axis, size),
                Action::ResetSize => self.desktop.set_width(None) | self.desktop.set_height(None),
                Action::ToggleFloating => self.drag.is_none() && self.desktop.toggle_floating(),
                Action::SwitchLayer => self.desktop.switch_layer(),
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
