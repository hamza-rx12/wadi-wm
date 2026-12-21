//! Commands specific to scrolling and its sizing and transfer conventions.
use super::*;
use crate::wm::Output;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Shift(Direction),
    Stack,
    Split,
    StackOrSplit(Direction),
    Workspace { number: u32, carry: bool },
    CycleWorkspace { forward: bool },
    StepWorkspace { step: WorkspaceStep, carry: bool },
    NextOutput(OutputAction),
    DirectionalOutput(Direction, OutputAction),
    Resize(Axis, i32),
    CycleWidth { forward: bool },
    SetSize(Axis, Size),
    ResetSize,
    ToggleFloating,
    SwitchLayer,
}

impl Desktop {
    fn set_size(&mut self, axis: Axis, size: Size) -> bool {
        match axis {
            Axis::Horizontal => self.set_width(Some(size)),
            Axis::Vertical => self.set_height(Some(size)),
        }
    }

    fn resize(&mut self, axis: Axis, delta: i32, slot: Option<Slot>) -> bool {
        let Some(slot) = slot else {
            return false;
        };
        let current = match axis {
            Axis::Horizontal => slot.width,
            Axis::Vertical => slot.height,
        } + 2 * slot.border;
        self.set_size(axis, Size::Pixels(current.saturating_add(delta).max(32)))
    }

    fn shift_selected(&mut self, dir: Direction, slot: Option<Slot>) -> bool {
        use crate::layout::Direction::*;
        let Some(rect) = slot
            .filter(|slot| slot.floating)
            .and_then(|s| s.local_rect())
        else {
            return self.shift(dir);
        };
        let (dx, dy) = match dir {
            Left => (-32, 0),
            Right => (32, 0),
            Up => (0, -32),
            Down => (0, 32),
        };
        self.set_position(rect.x.saturating_add(dx), rect.y.saturating_add(dy))
    }

    /// Apply one command. Only supply a cached slot if all earlier edits
    /// have already been arranged. Intermediate targets stay local.
    pub fn command(
        &mut self,
        command: Command,
        options: Options,
        widths: &[u16],
        outputs: impl Iterator<Item = Output> + Clone,
        hints: impl FnMut(WindowId) -> SizeHints,
        cached: Option<Slot>,
    ) -> bool {
        let selected = |desktop: &mut Desktop| {
            let id = desktop.focused()?;
            if let Some(slot) = cached.filter(|s| s.id == id) {
                return Some(slot);
            }
            let active = desktop.active_output()?;
            let area = outputs.clone().find(|o| o.id == active)?.usable?;
            let mut result = None;
            desktop.arrange_with_hints(active, area, options, hints, |s| {
                if s.id == id {
                    result = Some(s)
                }
            });
            result
        };
        match command {
            Command::Shift(dir) => {
                let slot = selected(self);
                self.shift_selected(dir, slot)
            }
            Command::Stack => self.stack_left(),
            Command::Split => self.split_right(),
            Command::StackOrSplit(side) => self.stack_or_split(side),
            Command::Workspace { number, carry } => self.select(number, carry),
            Command::CycleWorkspace { forward } => self.cycle_workspace(forward),
            Command::StepWorkspace { step, carry } => self.step_workspace(step, carry),
            Command::NextOutput(action) => self.next_output(action),
            Command::DirectionalOutput(direction, action) => {
                let active = self.active_output();
                let Some(origin) = outputs.clone().find(|o| Some(o.id) == active) else {
                    return false;
                };
                let available = outputs
                    .filter(|o| o.usable.is_some())
                    .map(|o| (o.id, o.area));
                neighboring_output(origin.area, direction, available)
                    .is_some_and(|target| self.switch_output(target, action))
            }
            Command::Resize(axis, delta) => {
                let slot = selected(self);
                self.resize(axis, delta, slot)
            }
            Command::CycleWidth { forward } => selected(self)
                .and_then(|slot| slot.width_preset(options, widths, forward))
                .is_some_and(|width| self.set_width(Some(width))),
            Command::SetSize(axis, size) => self.set_size(axis, size),
            Command::ResetSize => self.set_width(None) | self.set_height(None),
            Command::ToggleFloating => self.toggle_floating(),
            Command::SwitchLayer => self.switch_layer(),
        }
    }
}
