//! Workspace ownership and focus across logical outputs.
use crate::layout::{Direction, Options, Rect, Size, SizeHints, Slot, WindowId, Workspace};
use crate::wm::{
    Home, Live,
    state::{Reader, put},
};
use std::collections::BTreeMap;
mod actions;
mod descriptor;
mod drag;
pub use actions::{Axis, Command};
pub use descriptor::scrolling_definition;
pub use drag::{Drag, resize_rect};
mod output;
mod scrolling;
mod space;
pub use output::{OutputAction, neighboring_output};
pub use scrolling::{Scrolling, Settings};
use space::Space;
pub use wadi_engine::{DragKind, Edges, OutputId};

/// Move vertically through a screen's workspaces without wrapping.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkspaceStep {
    Up,
    Down,
}

/// One-time preferences for a newly announced window. A live parent supplies
/// the default screen, workspace and floating mode.
#[derive(Debug, Default, Copy, Clone, PartialEq, Eq)]
pub struct Placement {
    pub workspace: Option<u32>,
    pub floating: Option<bool>,
    pub width: Option<Size>,
    pub height: Option<Size>,
}

#[derive(Debug, Clone)]
struct Screen {
    output: Option<OutputId>,
    number: u32,
    current: Space,
    // Only nonempty inactive workspaces are retained.
    hidden: BTreeMap<u32, Space>,
}

impl Screen {
    fn new(output: Option<OutputId>) -> Self {
        Self {
            output,
            number: 1,
            current: Space::default(),
            hidden: BTreeMap::new(),
        }
    }

    fn select(&mut self, number: u32) -> bool {
        if number == 0 || self.number == number {
            return false;
        }
        let target = self.hidden.remove(&number).unwrap_or_default();
        let old = std::mem::replace(&mut self.current, target);
        if old.focused().is_some() {
            self.hidden.insert(self.number, old);
        }
        self.number = number;
        true
    }

    fn neighbor(&self, step: WorkspaceStep) -> Option<u32> {
        use std::ops::Bound::{Excluded, Unbounded};
        let entry = match step {
            WorkspaceStep::Up => self.hidden.range(..self.number).next_back(),
            WorkspaceStep::Down => self.hidden.range((Excluded(self.number), Unbounded)).next(),
        };
        entry.map(|(&number, _)| number)
    }

    fn remove(&mut self, id: WindowId) -> bool {
        if self.current.remove(id) {
            return true;
        }
        let Some((&number, ws)) = self
            .hidden
            .iter_mut()
            .find(|(_, ws)| ws.windows().any(|w| w == id))
        else {
            return false;
        };
        ws.remove(id);
        if ws.focused().is_none() {
            self.hidden.remove(&number);
        }
        true
    }

    fn windows(&self) -> impl Iterator<Item = WindowId> + '_ {
        self.current
            .windows()
            .chain(self.hidden.values().flat_map(Space::windows))
    }

    fn containing(&self, id: WindowId) -> Option<u32> {
        if self.current.windows().any(|w| w == id) {
            return Some(self.number);
        }
        self.hidden
            .iter()
            .find_map(|(&n, ws)| ws.windows().any(|w| w == id).then_some(n))
    }

    /// Preserve numbering where possible. On collision choose the lowest
    /// unused positive number. Transfer whole workspaces, including offset.
    fn accept(&mut self, preferred: u32, ws: Space, select: bool) {
        if ws.focused().is_none() {
            return;
        }
        let free = |number: &u32| {
            !self.hidden.contains_key(number)
                && (*number != self.number || self.current.focused().is_none())
        };
        let number = if free(&preferred) {
            preferred
        } else {
            (1..).find(free).unwrap_or(preferred)
        };
        if number == self.number {
            self.current = ws;
        } else {
            self.hidden.insert(number, ws);
            if select {
                self.select(number);
            }
        }
    }
}

/// The last screen is parked when its output disappears. This keeps window
/// membership and local focus valid even while every monitor is disconnected.
#[derive(Debug, Clone)]
pub struct Desktop {
    screens: Vec<Screen>,
    active: usize,
}

impl Default for Desktop {
    fn default() -> Self {
        Self {
            screens: vec![Screen::new(None)],
            active: 0,
        }
    }
}

impl Desktop {
    fn save(&self, out: &mut Vec<u8>) {
        put(out, self.screens.len() as u64);
        for s in &self.screens {
            put(out, s.output.is_some().into());
            put(out, s.output.map_or(0, |o| o.0));
            put(out, s.number.into());
            s.current.save(out);
            put(out, s.hidden.len() as u64);
            for (&number, space) in &s.hidden {
                put(out, number.into());
                space.save(out);
            }
        }
        put(out, self.active as u64);
    }

    /// Accept only a desktop that holds exactly these windows and outputs.
    fn read(from: &mut Reader, live: &Live) -> Option<Self> {
        let mut screens = Vec::new();
        for _ in 0..from.count()? {
            let connected = from.flag()?;
            let id = OutputId(from.number()?);
            let mut screen = Screen::new(connected.then_some(id));
            screen.number = from.number()?.try_into().ok()?;
            screen.current = Space::read(from)?;
            for _ in 0..from.count()? {
                let number = from.number()?.try_into().ok()?;
                let space = Space::read(from)?;
                if number == 0
                    || number == screen.number
                    || space.focused().is_none()
                    || screen.hidden.insert(number, space).is_some()
                {
                    return None;
                }
            }
            if screen.number == 0 {
                return None;
            }
            screens.push(screen);
        }
        let active = from.number()? as usize;
        if active >= screens.len() || !from.finished() {
            return None;
        }
        let desktop = Self { screens, active };
        let mut windows: Vec<_> = desktop.windows().collect();
        windows.sort_unstable();
        let mut outputs: Vec<_> = desktop.screens.iter().filter_map(|s| s.output).collect();
        outputs.sort_unstable_by_key(|o| o.0);
        let same = windows.iter().eq(live.windows().iter().map(|w| &w.id))
            && outputs.iter().eq(live.outputs().iter().map(|o| &o.id))
            && desktop.screens.len() == outputs.len().max(1);
        same.then_some(desktop)
    }

    pub fn active_output(&self) -> Option<OutputId> {
        self.screens[self.active].output
    }
    pub fn number(&self) -> u32 {
        self.screens[self.active].number
    }
    pub fn focused(&self) -> Option<WindowId> {
        self.screens[self.active].current.focused()
    }

    pub fn windows(&self) -> impl Iterator<Item = WindowId> + '_ {
        self.screens.iter().flat_map(Screen::windows)
    }
    /// Whether a window is on the workspace that has the focus.
    pub fn has_here(&self, id: WindowId) -> bool {
        let mut windows = self.screens[self.active].current.windows();
        windows.any(|w| w == id)
    }

    pub fn connect(&mut self, output: OutputId) -> bool {
        if self.screens.iter().any(|s| s.output == Some(output)) {
            return false;
        }
        if self.screens[0].output.is_none() {
            self.screens[0].output = Some(output);
        } else {
            self.screens.push(Screen::new(Some(output)));
        }
        true
    }

    pub fn disconnect(&mut self, output: OutputId) -> bool {
        let Some(i) = self.screens.iter().position(|s| s.output == Some(output)) else {
            return false;
        };
        if self.screens.len() == 1 {
            self.screens[0].output = None;
            return true;
        }
        let was_active = i == self.active;
        let removed = self.screens.remove(i);
        if i < self.active || self.active == self.screens.len() {
            self.active -= 1;
        }
        let destination = &mut self.screens[self.active];
        destination.accept(removed.number, removed.current, was_active);
        for (number, ws) in removed.hidden {
            destination.accept(number, ws, false);
        }
        true
    }

    pub fn insert(&mut self, id: WindowId) -> bool {
        self.open(id, None, Placement::default())
    }

    /// Insert and follow the new window. Resolve the parent before changing
    /// selection so a duplicate or invalid request leaves the desktop intact.
    pub fn open(&mut self, id: WindowId, parent: Option<WindowId>, placement: Placement) -> bool {
        if placement.workspace == Some(0) || self.windows().any(|w| w == id) {
            return false;
        }
        let location = parent.and_then(|p| {
            self.screens
                .iter()
                .enumerate()
                .find_map(|(i, s)| s.containing(p).map(|n| (i, n)))
        });
        if let Some((screen, number)) = location {
            self.active = screen;
            self.select(placement.workspace.unwrap_or(number), false);
            if let Some(p) = parent {
                self.current().focus(p);
            }
        } else if let Some(number) = placement.workspace {
            self.select(number, false);
        }
        let space = self.current();
        if placement.floating.unwrap_or(location.is_some()) {
            space.insert_float(id);
        } else {
            space.insert(id);
        }
        if placement.width.is_some() {
            space.set_width(placement.width);
        }
        if placement.height.is_some() {
            space.set_height(placement.height);
        }
        true
    }

    pub fn remove(&mut self, id: WindowId) -> bool {
        self.screens.iter_mut().any(|s| s.remove(id))
    }

    /// Return to a dialog's parent only if it still belongs to this workspace.
    pub fn close(&mut self, id: WindowId, parent: Option<WindowId>) -> bool {
        let selected = self.focused() == Some(id);
        let removed = self.remove(id);
        if selected && let Some(parent) = parent {
            self.current().focus(parent);
        }
        removed
    }

    /// Only visible workspaces can be targeted by a pointer interaction.
    pub fn focus(&mut self, id: WindowId) -> bool {
        let previous = self.focused();
        for (i, screen) in self.screens.iter_mut().enumerate() {
            if screen.current.focused() == Some(id) || screen.current.focus(id) {
                let changed = previous != Some(id);
                self.active = i;
                return changed;
            }
        }
        false
    }

    /// Focus a window wherever it is, by switching to its workspace.
    pub fn reveal(&mut self, id: WindowId) -> bool {
        if self
            .screens
            .iter()
            .any(|s| s.current.windows().any(|w| w == id))
        {
            return self.focus(id);
        }
        let place = self.screens.iter_mut().enumerate().find_map(|(i, screen)| {
            let mut spaces = screen.hidden.iter_mut();
            spaces.find_map(|(&number, space)| space.focus(id).then_some((i, number)))
        });
        place.is_some_and(|(i, number)| self.switch_to(i, number, false))
    }

    /// Those with windows and the shown ones, with their output and whether
    /// they are shown.
    pub fn workspaces(&self) -> impl Iterator<Item = (OutputId, u32, bool)> + '_ {
        let screens = || self.screens.iter().filter_map(|s| Some((s.output?, s)));
        let hidden = screens().flat_map(|(output, screen)| {
            let numbers = screen.hidden.keys();
            numbers.map(move |&number| (output, number, false))
        });
        let shown = screens().map(|(output, screen)| (output, screen.number, true));
        shown.chain(hidden)
    }

    /// The workspace of each window. Without an output there is none.
    pub fn homes(&self) -> impl Iterator<Item = Home> + '_ {
        let screens = self.screens.iter().filter_map(|s| Some((s.output?, s)));
        screens.flat_map(|(output, screen)| {
            let shown = std::iter::once((screen.number, &screen.current));
            let spaces = shown.chain(screen.hidden.iter().map(|(&n, space)| (n, space)));
            spaces.flat_map(move |(number, space)| {
                space.windows().map(move |window| Home {
                    window,
                    output,
                    number,
                })
            })
        })
    }

    /// Show a workspace of an output, which may be empty.
    pub fn choose(&mut self, output: OutputId, number: u32) {
        let mut screens = self.screens.iter_mut();
        if let Some(screen) = screens.find(|s| s.output == Some(output)) {
            screen.select(number);
        }
    }

    /// Take over a window from another policy without showing its workspace.
    /// A dialog of a window here floats.
    pub fn settle(&mut self, home: Home, parent: Option<WindowId>) -> bool {
        let known = |id| self.windows().any(|w| w == id);
        let floating = parent.is_some_and(known);
        if home.number == 0 || known(home.window) {
            return false;
        }
        let mut screens = self.screens.iter_mut();
        let Some(screen) = screens.find(|s| s.output == Some(home.output)) else {
            return false;
        };
        let space = if screen.number == home.number {
            &mut screen.current
        } else {
            screen.hidden.entry(home.number).or_default()
        };
        if floating {
            space.insert_float(home.window);
        } else {
            space.insert(home.window);
        }
        true
    }

    /// Go to a workspace that exists, on any output.
    pub fn show(&mut self, output: OutputId, number: u32) -> bool {
        let Some(index) = self.screens.iter().position(|s| s.output == Some(output)) else {
            return false;
        };
        let screen = &self.screens[index];
        if screen.number == number {
            return std::mem::replace(&mut self.active, index) != index;
        }
        screen.hidden.contains_key(&number) && self.switch_to(index, number, false)
    }

    /// Select a positive workspace number on the active output. Carrying
    /// follows the focused window and fails if there is no selection.
    pub fn select(&mut self, number: u32, carry: bool) -> bool {
        if number == 0 || number == self.number() {
            return false;
        }
        self.switch_to(self.active, number, carry)
    }

    fn switch_to(&mut self, index: usize, number: u32, carry: bool) -> bool {
        let carried = if carry {
            let Some(window) = self.focused().and_then(|id| self.current().take(id)) else {
                return false;
            };
            Some(window)
        } else {
            None
        };
        self.active = index;
        self.screens[index].select(number);
        if let Some(window) = carried {
            self.current().receive(window);
        }
        true
    }

    pub fn cycle_workspace(&mut self, forward: bool) -> bool {
        let screen = &self.screens[self.active];
        let target = if forward {
            screen
                .neighbor(WorkspaceStep::Down)
                .or_else(|| screen.hidden.keys().next().copied())
        } else {
            screen
                .neighbor(WorkspaceStep::Up)
                .or_else(|| screen.hidden.keys().next_back().copied())
        };
        target.is_some_and(|n| self.select(n, false))
    }

    /// Skip gaps between occupied workspaces. Keep workspace 1 reachable
    /// and offer one empty destination after the last occupied workspace.
    /// A direct jump to a higher empty number already fills that role.
    pub fn step_workspace(&mut self, step: WorkspaceStep, carry: bool) -> bool {
        let screen = &self.screens[self.active];
        let target = screen.neighbor(step).or_else(|| match step {
            WorkspaceStep::Up => Some(1),
            WorkspaceStep::Down if screen.current.focused().is_some() => {
                screen.number.checked_add(1)
            }
            WorkspaceStep::Down => None,
        });
        target.is_some_and(|n| self.select(n, carry))
    }

    fn current(&mut self) -> &mut Space {
        &mut self.screens[self.active].current
    }
    pub fn toggle_floating(&mut self) -> bool {
        self.current().toggle_floating()
    }
    pub fn switch_layer(&mut self) -> bool {
        self.current().switch_layer()
    }
    pub fn set_position(&mut self, x: i32, y: i32) -> bool {
        self.current().set_position(x, y)
    }
    pub fn navigate(&mut self, dir: Direction) -> bool {
        self.current().navigate(dir)
    }
    pub fn shift(&mut self, dir: Direction) -> bool {
        self.current()
            .selected_tiles()
            .is_some_and(|tiles| tiles.shift(dir))
    }
    pub fn stack_left(&mut self) -> bool {
        self.current()
            .selected_tiles()
            .is_some_and(Workspace::stack_left)
    }
    pub fn split_right(&mut self) -> bool {
        self.current()
            .selected_tiles()
            .is_some_and(Workspace::split_right)
    }
    pub fn stack_or_split(&mut self, side: Direction) -> bool {
        self.current()
            .selected_tiles()
            .is_some_and(|tiles| tiles.stack_or_split(side))
    }
    pub fn set_height(&mut self, height: Option<Size>) -> bool {
        self.current().set_height(height)
    }
    pub fn set_width(&mut self, width: Option<Size>) -> bool {
        self.current().set_width(width)
    }

    /// Emit slots for one output's selected workspace. The caller supplies
    /// the global logical work area after any panel reservations.
    pub fn arrange(
        &mut self,
        output: OutputId,
        area: Rect,
        options: Options,
        emit: impl FnMut(Slot),
    ) {
        self.arrange_with_hints(output, area, options, |_| SizeHints::default(), emit);
    }

    /// Floating sizes respect client hints. Tiled windows share a column's
    /// width and retain their slots regardless of individual preferences.
    pub fn arrange_with_hints(
        &mut self,
        output: OutputId,
        area: Rect,
        options: Options,
        hints: impl FnMut(WindowId) -> SizeHints,
        emit: impl FnMut(Slot),
    ) {
        if let Some(screen) = self.screens.iter_mut().find(|s| s.output == Some(output)) {
            screen.current.arrange(area, options, hints, emit);
        }
    }
}
