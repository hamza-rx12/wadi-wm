//! Logical inventory and atomic window decisions. No display handles or wire IDs.
#![forbid(unsafe_code)]
// `#[inline]` marks what runs for every window of a decision. Without it, other
// crates pay for a call each time, up to 47% more cycles in the benches.
pub mod descriptor;
mod engine;
mod geometry;
pub mod state;

#[cfg(feature = "count-calls")]
thread_local! {
    static CALLS: std::cell::Cell<(u64,u64)> = const { std::cell::Cell::new((0,0)) };
}

#[cfg(feature = "count-calls")]
#[doc(hidden)]
pub fn wm_calls() -> (u64, u64) {
    CALLS.get()
}
pub use engine::{Candidate, Decision, DragKind, Edges, Engine, Error, Event, Handover, Now, Wm};
pub use geometry::{Direction, Frame, Rect, Size, SizeHints, Slot};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct WindowId(pub u64);

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct OutputId(pub u64);

/// Full logical bounds and the usable intersection after reservations.
/// A connected output may temporarily have no usable area.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Output {
    pub id: OutputId,
    pub area: Rect,
    pub usable: Option<Rect>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Window {
    pub id: WindowId,
    /// A parent can disappear independently. Resolve it against live IDs.
    pub parent: Option<WindowId>,
    /// Preferred content bounds. A WM that has to fill a space can ignore them.
    pub hints: SizeHints,
    pub focusable: bool,
}

impl Window {
    pub fn new(id: WindowId) -> Self {
        Self {
            id,
            parent: None,
            hints: SizeHints::default(),
            focusable: true,
        }
    }
}

/// Apply in delivery order. IDs increase within each object kind, even
/// when a compositor reuses a wire ID. Updates never create missing objects.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Change {
    Open(Window),
    Update(Window),
    Close(WindowId),
    Connect(Output),
    Output(Output),
    Disconnect(OutputId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Target {
    Hidden(WindowId),
    /// Hidden until the user brings it back, which bars and docks show.
    Minimized(WindowId),
    /// Offscreen slots remain placed, even if clipping produces no frame.
    Placed(OutputId, Slot),
}

impl Target {
    pub fn id(self) -> WindowId {
        match self {
            Self::Hidden(id) | Self::Minimized(id) => id,
            Self::Placed(_, slot) => slot.id,
        }
    }
}

/// What a WM can do with a window besides placing it. Its definition says so, and
/// it never changes. Apps and bars offer only that. The WM never hears of the rest.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Abilities {
    pub maximize: bool,
    /// Such a WM also brings a window back on [Event::Reveal].
    pub minimize: bool,
}

/// Windows that an output can show together, such as a workspace or a tag. A WM
/// reports its groups for bars. The engine only passes them on.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Group {
    pub output: OutputId,
    /// Not zero, and unique on this output.
    pub number: u32,
    /// Empty for a group that has just a number.
    pub name: String,
    /// One output can show several.
    pub shown: bool,
}

impl Group {
    /// The most that a decision can hold, and the bytes of a name.
    pub const LIMIT: usize = 128;
    pub const NAME: usize = 64;

    fn key(&self) -> (u64, u32) {
        (self.output.0, self.number)
    }
}

/// The group of a window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Home {
    pub window: WindowId,
    pub output: OutputId,
    /// Not zero.
    pub number: u32,
}

/// What a WM finds when it takes over from another one. It names only live
/// windows and outputs, and is empty at a start or after a failure. A WM without
/// groups in between passes on what it found.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Past {
    active: Option<OutputId>,
    shown: Vec<(OutputId, u32)>,
    homes: Vec<Home>,
}

impl Past {
    pub fn active(&self) -> Option<OutputId> {
        self.active
    }
    /// The lowest number, if the output showed several.
    pub fn shown(&self) -> &[(OutputId, u32)] {
        &self.shown
    }
    pub fn shown_on(&self, id: OutputId) -> Option<u32> {
        let mut shown = self.shown.iter();
        shown.find(|(output, _)| *output == id).map(|(_, n)| *n)
    }
    /// By window. New windows are missing.
    pub fn homes(&self) -> &[Home] {
        &self.homes
    }
    pub fn home(&self, id: WindowId) -> Option<Home> {
        let i = self.homes.binary_search_by_key(&id, |h| h.window).ok()?;
        Some(self.homes[i])
    }

    /// Leave this behind, with what the WM in use says now. The windows of an
    /// output that is gone keep their number on the active one.
    fn after(&self, live: &Live, last: &Accepted, homes: Vec<Home>) -> Self {
        let active = last.active();
        // Without an answer, older facts count only if there are no newer ones.
        let silent = homes.is_empty() && last.groups().is_empty();
        let mut shown: Vec<_> = if silent {
            self.shown.clone()
        } else {
            let shown = last.groups().iter().filter(|g| g.shown);
            shown
                .map(Group::key)
                .map(|(o, n)| (OutputId(o), n))
                .collect()
        };
        shown.dedup_by_key(|(output, _)| *output);
        shown.retain(|(output, _)| live.output(*output).is_some());
        let mut homes = if silent { self.homes.clone() } else { homes };
        homes.sort_by_key(|h| h.window);
        homes.dedup_by_key(|h| h.window);
        homes.retain_mut(|h| {
            if live.output(h.output).is_none()
                && let Some(output) = active
            {
                h.output = output;
            }
            h.number > 0 && live.window(h.window).is_some() && live.output(h.output).is_some()
        });
        Self {
            active,
            shown,
            homes,
        }
    }
}

/// Wadi prints these names for whoever writes a WM. A wrong [Group] is a
/// `Workspace` here, because a WM in Lua returns `workspaces`.
#[derive(Debug, Eq, PartialEq)]
pub enum Invalid {
    Window(WindowId),
    Output(OutputId),
    Duplicate(WindowId),
    Missing(WindowId),
    Geometry(WindowId),
    Focus(WindowId),
    Stack,
    TooManyTargets,
    Workspace(OutputId, u32),
    TooManyWorkspaces,
}

#[derive(Clone, Default)]
pub struct Live {
    windows: Vec<Window>,
    outputs: Vec<Output>,
    last_window: Option<WindowId>,
    last_output: Option<OutputId>,
}

impl Live {
    pub fn windows(&self) -> &[Window] {
        &self.windows
    }
    pub fn outputs(&self) -> &[Output] {
        &self.outputs
    }
    fn index(&self, id: WindowId) -> Result<usize, Invalid> {
        self.windows
            .binary_search_by_key(&id, |w| w.id)
            .map_err(|_| Invalid::Window(id))
    }
    pub fn window(&self, id: WindowId) -> Option<&Window> {
        self.index(id).ok().map(|i| &self.windows[i])
    }
    pub fn output(&self, id: OutputId) -> Option<&Output> {
        self.outputs.iter().find(|o| o.id == id)
    }
}

/// The last decision that passed every check, without what has disappeared since.
/// Targets are in stable ID order. Stacking includes hidden windows, bottom first.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Accepted {
    targets: Vec<Target>,
    stack: Vec<WindowId>,
    active: Option<OutputId>,
    focus: Option<WindowId>,
    /// The mouse holds the focused window. Never true without one.
    grab: bool,
    groups: Vec<Group>,
}

impl Accepted {
    pub fn targets(&self) -> &[Target] {
        &self.targets
    }
    pub fn stack(&self) -> &[WindowId] {
        &self.stack
    }
    pub fn active(&self) -> Option<OutputId> {
        self.active
    }
    pub fn focus(&self) -> Option<WindowId> {
        self.focus
    }
    /// The window that the mouse moves or resizes, which always has the focus.
    pub fn grab(&self) -> Option<WindowId> {
        self.focus.filter(|_| self.grab)
    }
    fn unfocus(&mut self, id: WindowId) {
        if self.focus == Some(id) {
            self.focus = None;
            self.grab = false;
        }
    }
    /// By output and number. Empty if the WM has none.
    pub fn groups(&self) -> &[Group] {
        &self.groups
    }
    pub fn target(&self, id: WindowId) -> Option<Target> {
        self.targets
            .binary_search_by_key(&id, |t| t.id())
            .ok()
            .map(|i| self.targets[i])
    }
}

/// Each live window has exactly one target, regardless of how a WM groups them.
/// Lifecycle invalidation is immediate and survives a rejected batch.
#[derive(Default)]
pub struct Inventory {
    live: Live,
    accepted: Accepted,
    // Opens append to both sorted lists. Only the committed prefix may
    // omit a target. New entries stay safely hidden pending publication.
    committed: usize,
    scratch: Vec<Target>,
    seen: Vec<bool>,
    spare: Vec<Group>,
}

fn check_output(output: Output) -> Result<(), Invalid> {
    let r = output.area;
    if r.width < 0
        || r.height < 0
        || r.x.checked_add(r.width).is_none()
        || r.y.checked_add(r.height).is_none()
        || output.usable.is_some_and(|u| r.intersection(u) != Some(u))
    {
        return Err(Invalid::Output(output.id));
    }
    Ok(())
}

impl Inventory {
    pub fn live(&self) -> &Live {
        &self.live
    }
    pub fn accepted(&self) -> &Accepted {
        &self.accepted
    }

    /// Returns false for an identical report. Retirement and loss of usable
    /// geometry take precedence over an old focus or placement.
    pub fn apply(&mut self, change: Change) -> Result<bool, Invalid> {
        let live = &mut self.live;
        let accepted = &mut self.accepted;
        match change {
            Change::Open(w) => {
                if live.last_window.is_some_and(|last| last >= w.id) {
                    return Err(Invalid::Window(w.id));
                }
                live.last_window = Some(w.id);
                live.windows.push(w);
                accepted.targets.push(Target::Hidden(w.id));
                accepted.stack.push(w.id);
            }
            Change::Update(w) => {
                let i = live.index(w.id)?;
                if live.windows[i] == w {
                    return Ok(false);
                }
                live.windows[i] = w;
                if !w.focusable {
                    accepted.unfocus(w.id);
                }
            }
            Change::Close(id) => {
                let i = live.index(id)?;
                live.windows.remove(i);
                accepted.targets.remove(i);
                accepted.stack.retain(|&w| w != id);
                if i < self.committed {
                    self.committed -= 1;
                }
                accepted.unfocus(id);
            }
            Change::Connect(o) => {
                check_output(o)?;
                if live.last_output.is_some_and(|last| last.0 >= o.id.0) {
                    return Err(Invalid::Output(o.id));
                }
                live.last_output = Some(o.id);
                live.outputs.push(o);
            }
            Change::Output(o) => {
                check_output(o)?;
                let old = live
                    .outputs
                    .iter_mut()
                    .find(|p| p.id == o.id)
                    .ok_or(Invalid::Output(o.id))?;
                if *old == o {
                    return Ok(false);
                }
                let invalidate = old.usable != o.usable;
                *old = o;
                if invalidate {
                    self.park(o.id);
                }
            }
            Change::Disconnect(id) => {
                let i = live
                    .outputs
                    .iter()
                    .position(|p| p.id == id)
                    .ok_or(Invalid::Output(id))?;
                live.outputs.remove(i);
                accepted.groups.retain(|g| g.output != id);
                if accepted.active == Some(id) {
                    accepted.active = None;
                }
                self.park(id);
            }
        }
        Ok(true)
    }

    fn park(&mut self, id: OutputId) {
        for target in &mut self.accepted.targets {
            if let Target::Placed(output, slot) = *target
                && output == id
            {
                *target = Target::Hidden(slot.id);
                if self.accepted.focus == Some(slot.id) {
                    self.accepted.focus = None;
                    self.accepted.grab = false;
                }
            }
        }
    }

    /// The button is up, or nobody is left who could move the window.
    pub fn release(&mut self) {
        self.accepted.grab = false;
    }

    /// An omitted existing target retains its placement. Omit the entire stack
    /// to keep its lifecycle-adjusted order. The rest is explicit.
    /// A `grab` is always one of the focused window.
    /// The host can still deny keyboard focus e.g. during a lock.
    pub fn publish(
        &mut self,
        targets: &[Target],
        stack: Option<&[WindowId]>,
        active: Option<OutputId>,
        focus: Option<WindowId>,
        grab: bool,
        groups: &[Group],
    ) -> Result<&Accepted, Invalid> {
        self.stage(targets, false)?;
        // Reuse the last list, including the memory of its names.
        let mut next = std::mem::take(&mut self.spare);
        groups.clone_into(&mut next);
        let result = self
            .commit(stack, active, focus, grab, &mut next)
            .map(|_| ());
        self.spare = next;
        result.map(|()| &self.accepted)
    }

    fn check_groups(&self, sorted: &[Group]) -> Result<(), Invalid> {
        if sorted.len() > Group::LIMIT {
            return Err(Invalid::TooManyWorkspaces);
        }
        let mut previous = None;
        for g in sorted {
            if g.number == 0
                || g.name.len() > Group::NAME
                || g.name.chars().any(char::is_control)
                || previous.replace(g.key()) == Some(g.key())
                || self.live.output(g.output).is_none()
            {
                return Err(Invalid::Workspace(g.output, g.number));
            }
        }
        Ok(())
    }

    // Normalize partial or unordered input into one target per live ID.
    fn stage(&mut self, targets: &[Target], hide_rest: bool) -> Result<(), Invalid> {
        let n = self.live.windows.len();
        if targets.len() > n {
            return Err(Invalid::TooManyTargets);
        }
        self.seen.resize(n, false);
        self.seen.fill(false);
        if hide_rest {
            self.scratch.clear();
            self.scratch
                .extend(self.live.windows.iter().map(|w| Target::Hidden(w.id)));
        } else {
            self.scratch.clone_from(&self.accepted.targets);
        }
        for (pos, &target) in targets.iter().enumerate() {
            let id = target.id();
            let i = if self.live.windows[pos].id == id {
                pos
            } else {
                self.live.index(id)?
            };
            if std::mem::replace(&mut self.seen[i], true) {
                return Err(Invalid::Duplicate(id));
            }
            self.scratch[i] = target;
        }
        if !hide_rest
            && let Some(missing) = self.seen[self.committed..].iter().position(|&seen| !seen)
        {
            return Err(Invalid::Missing(
                self.live.windows[self.committed + missing].id,
            ));
        }
        Ok(())
    }

    // Scratch is complete and ordered. Check everything before swapping any
    // part of the accepted decision. The old groups are left in the list.
    fn commit(
        &mut self,
        stack: Option<&[WindowId]>,
        active: Option<OutputId>,
        focus: Option<WindowId>,
        grab: bool,
        groups: &mut Vec<Group>,
    ) -> Result<&Accepted, Invalid> {
        let n = self.live.windows.len();
        groups.sort_unstable_by_key(Group::key);
        self.check_groups(groups)?;
        if let Some(id) = active
            && self.live.output(id).is_none()
        {
            return Err(Invalid::Output(id));
        }
        for &target in &self.scratch {
            if let Target::Placed(output, slot) = target {
                let area = self
                    .live
                    .output(output)
                    .and_then(|o| o.usable)
                    .ok_or(Invalid::Output(output))?;
                if area != slot.work_area() || !slot.valid() {
                    return Err(Invalid::Geometry(slot.id));
                }
            }
        }
        if let Some(id) = focus {
            let i = self.live.index(id)?;
            if !self.live.windows[i].focusable
                || !matches!(self.scratch[i],
                    Target::Placed(output, slot) if Some(output) == active && slot.frame((slot.width, slot.height)).is_some()
                )
            {
                return Err(Invalid::Focus(id));
            }
        }
        if let Some(order) = stack {
            if order.len() != n {
                return Err(Invalid::Stack);
            }
            self.seen.resize(n, false);
            self.seen.fill(false);
            for &id in order {
                let i = self.live.index(id)?;
                if std::mem::replace(&mut self.seen[i], true) {
                    return Err(Invalid::Stack);
                }
            }
            self.accepted.stack.copy_from_slice(order);
        }
        std::mem::swap(&mut self.accepted.targets, &mut self.scratch);
        self.accepted.focus = focus;
        self.accepted.grab = grab && focus.is_some();
        self.accepted.active = active;
        std::mem::swap(&mut self.accepted.groups, groups);
        self.committed = n;
        Ok(&self.accepted)
    }
}
