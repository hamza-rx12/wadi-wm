use super::*;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Edges {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragKind {
    Move,
    Resize(Edges),
}

/// Semantic inputs. A policy with no extra commands can use `C = ()`.
#[derive(Debug, Clone, Copy)]
pub enum Event<C, Placement = ()> {
    /// Open after the host has compiled the initial metadata batch.
    OpenWith(Window, Placement),
    /// A grab uses the last submitted sample and cumulative logical deltas.
    BeginDrag {
        sample: Slot,
        moving: bool,
        kind: DragKind,
        /// Where the pointer holds the window, from its outer corner.
        grip: (i32, i32),
    },
    Drag {
        id: WindowId,
        delta: (i32, i32),
    },
    EndDrag(WindowId),
    Change(Change),
    /// The user chose a window that they can see.
    Focus(WindowId),
    /// Bring a window to the user, wherever it is. It can be minimized.
    Reveal(WindowId),
    /// Fill the usable area with a window, or return it to its old place. The
    /// policy can refuse, for example a window that cannot grow.
    Maximize(WindowId, bool),
    /// Put a window away until it is revealed.
    Minimize(WindowId),
    /// Show a workspace that the last decision reported, and go there.
    Workspace(OutputId, u32),
    Navigate(Direction),
    Command(C),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Invalid(Invalid),
    Policy(&'static str),
    Failed,
    /// A candidate cannot displace an unfinished batch.
    Pending,
}

/// Facts after the current change, plus the previous window on update/close.
/// Prior targets are safe to reuse for relative edits only while clean.
pub struct View<'a, S> {
    pub live: &'a Live,
    pub previous: &'a Decisions,
    pub settings: &'a S,
    pub dirty: bool,
    pub old_window: Option<Window>,
}

/// A single policy owns its private grouping and selection. Initialization
/// rebuilds from all current facts. Each ordered update returns whether it
/// needs a new decision. Settings changes also trigger a proposal.
pub trait Policy {
    type Command;
    type Placement;
    type Settings: PartialEq;
    fn abilities(&self) -> Abilities {
        Abilities::default()
    }
    /// Begin with these facts. A policy with workspaces leaves each window
    /// where the `past` has it.
    fn initialize(
        &mut self,
        live: &Live,
        past: &Past,
        settings: &Self::Settings,
    ) -> Result<(), &'static str>;
    fn update(
        &mut self,
        view: View<'_, Self::Settings>,
        event: Event<Self::Command, Self::Placement>,
    ) -> Result<bool, &'static str>;
    fn propose(
        &mut self,
        view: View<'_, Self::Settings>,
        out: &mut Proposal,
    ) -> Result<(), &'static str>;

    /// The workspace of each window, for another policy that takes over. It
    /// may still be refused, so change nothing. Empty without workspaces.
    fn homes(&self) -> Vec<Home> {
        Vec::new()
    }

    /// Append everything a fresh policy needs to continue from here. Leave
    /// out active grabs, which end with the process. Called after each
    /// accepted batch, so keep it cheap. Return false to start over instead.
    fn save(&self, _out: &mut Vec<u8>) -> bool {
        false
    }

    /// Replaces `initialize` on a fresh policy. `live` holds the facts from
    /// the moment of saving. Refuse state that does not match them exactly.
    /// Later changes arrive through `update`.
    fn restore(
        &mut self,
        _state: &[u8],
        _live: &Live,
        _settings: &Self::Settings,
    ) -> Result<(), &'static str> {
        Err("policy does not restore state")
    }
}

/// Reused, bounded output for a single proposal. By default omitted targets
/// and stack order are retained. Set active output, focus and workspaces
/// each time.
#[derive(Default)]
pub struct Proposal {
    pub active: Option<OutputId>,
    pub focus: Option<WindowId>,
    pub hide_rest: bool,
    /// Raise the validated focus after any explicit restacking.
    pub raise_focus: bool,
    targets: Vec<Target>,
    stack: Vec<WindowId>,
    workspaces: Vec<Workspace>,
    replace_stack: bool,
    limit: usize,
    invalid: Option<Invalid>,
}

impl Proposal {
    fn reset(&mut self, limit: usize) {
        *self = Self {
            targets: std::mem::take(&mut self.targets),
            stack: std::mem::take(&mut self.stack),
            workspaces: std::mem::take(&mut self.workspaces),
            limit,
            ..Self::default()
        };
        self.targets.clear();
        self.stack.clear();
        self.workspaces.clear();
    }

    #[inline]
    pub fn target(&mut self, target: Target) {
        if self.targets.len() == self.limit {
            self.invalid = Some(Invalid::TooManyTargets);
        } else {
            self.targets.push(target);
        }
    }

    /// The order does not matter.
    #[inline]
    pub fn workspace(&mut self, workspace: Workspace) {
        if self.workspaces.len() == Workspace::LIMIT {
            self.invalid = Some(Invalid::TooManyWorkspaces);
        } else {
            self.workspaces.push(workspace);
        }
    }

    pub fn restack(&mut self, order: &[WindowId]) {
        if order.len() != self.limit {
            self.invalid = Some(Invalid::Stack);
        } else {
            self.replace_stack = true;
            self.stack.clear();
            self.stack.extend_from_slice(order);
        }
    }
}

/// Apply input in order and publish at most once per batch. An empty batch
/// reuses the cache. On failure keep feeding lifecycle facts, then extract
/// the inventory to initialize a fresh policy. Never resume a failed policy.
///
/// This complete policy shows one window at a time and hides the others.
///
/// ```
/// use wadi_engine::*;
///
/// #[derive(Default)]
/// struct OneAtATime { chosen: Option<WindowId> }
///
/// impl Policy for OneAtATime {
///     type Command = ();
///     type Placement = ();
///     type Settings = ();
///
///     fn initialize(&mut self, live: &Live, _: &Past, _: &()) -> Result<(), &'static str> {
///         self.chosen = live.windows().last().map(|w| w.id);
///         Ok(())
///     }
///
///     fn update(&mut self, view: View<()>, event: Event<()>) -> Result<bool, &'static str> {
///         match event {
///             Event::Focus(id) | Event::Reveal(id) => self.chosen = Some(id),
///             Event::Change(Change::Open(w)) => self.chosen = Some(w.id),
///             Event::Change(Change::Close(id)) if self.chosen == Some(id) => {
///                 self.chosen = view.live.windows().last().map(|w| w.id);
///             }
///             _ => return Ok(false),
///         }
///         Ok(true)
///     }
///
///     fn propose(&mut self, view: View<()>, out: &mut Proposal) -> Result<(), &'static str> {
///         out.hide_rest = true;
///         let Some(Output { id, usable: Some(area), .. }) = view.live.outputs().first() else {
///             return Ok(());
///         };
///         out.active = Some(*id);
///         if let Some(w) = self.chosen.and_then(|id| view.live.window(id)) {
///             let slot = Slot::new(w.id, *area, *area, 0, false).ok_or("no room")?;
///             out.target(Target::Placed(*id, slot));
///             out.focus = w.focusable.then_some(w.id);
///         }
///         Ok(())
///     }
/// }
///
/// let mut wm = Engine::new(OneAtATime::default(), ());
/// let area = Rect { x: 0, y: 0, width: 800, height: 600 };
/// let output = Output { id: OutputId(1), area, usable: Some(area) };
/// let first = wm.dispatch([
///     Event::Change(Change::Connect(output)),
///     Event::Change(Change::Open(Window::new(WindowId(1)))),
///     Event::Change(Change::Open(Window::new(WindowId(2)))),
/// ]).unwrap();
/// assert_eq!(first.focus(), Some(WindowId(2)));
/// let second = wm.dispatch([Event::Focus(WindowId(1))]).unwrap();
/// assert_eq!(second.focus(), Some(WindowId(1)));
/// assert_eq!(second.target(WindowId(2)), Some(Target::Hidden(WindowId(2))));
/// let third = wm.dispatch([Event::Change(Change::Close(WindowId(1)))]).unwrap();
/// assert_eq!(third.focus(), Some(WindowId(2)));
/// ```
pub struct Engine<P: Policy> {
    inventory: Inventory,
    policy: P,
    settings: P::Settings,
    proposal: Proposal,
    past: Past,
    dirty: bool,
    failed: bool,
    initialized: bool,
}

impl<P: Policy> Engine<P> {
    /// Begin empty. Initialization is fallible and leaves the inventory
    /// available even on error. Use `from_inventory` for existing clients.
    pub fn new(policy: P, settings: P::Settings) -> Self {
        Self::from_inventory(policy, settings, Inventory::default())
    }

    pub fn from_inventory(policy: P, settings: P::Settings, inventory: Inventory) -> Self {
        Self {
            inventory,
            policy,
            settings,
            proposal: Proposal::default(),
            past: Past::default(),
            dirty: false,
            failed: false,
            initialized: false,
        }
    }

    fn initialize(&mut self) -> Result<(), Error> {
        if self.initialized || self.failed {
            return Ok(());
        }
        self.failed = true;
        self.policy
            .initialize(self.inventory.live(), &self.past, &self.settings)
            .map_err(Error::Policy)?;
        self.dirty |= !self.live().windows().is_empty() || !self.live().outputs().is_empty();
        self.initialized = true;
        self.failed = false;
        Ok(())
    }

    /// Continue from state saved by the same kind of policy. The inventory
    /// holds the facts and decisions accepted with it. Discard this engine
    /// on failure, since its policy may be half filled.
    pub fn restore(&mut self, inventory: Inventory, state: &[u8]) -> Result<&Decisions, Error> {
        if self.initialized || self.failed {
            return Err(Error::Failed);
        }
        self.failed = true;
        self.inventory = inventory;
        self.policy
            .restore(state, self.inventory.live(), &self.settings)
            .map_err(Error::Policy)?;
        self.initialized = true;
        self.dirty = true;
        self.failed = false;
        self.finish()
    }

    /// Append the state behind the last decision. False if there is none,
    /// or if it is larger than a host keeps.
    pub fn save(&self, out: &mut Vec<u8>) -> bool {
        self.initialized
            && !self.failed
            && !self.dirty
            && self.policy.save(out)
            && out.len() <= super::state::LIMIT
    }

    pub fn live(&self) -> &Live {
        self.inventory.live()
    }
    pub fn decisions(&self) -> &Decisions {
        self.inventory.decisions()
    }
    pub fn into_inventory(self) -> Inventory {
        self.inventory
    }
    pub fn settings(&self) -> &P::Settings {
        &self.settings
    }
    pub fn dirty(&self) -> bool {
        self.dirty
    }
    pub fn failed(&self) -> bool {
        self.failed
    }
    pub fn policy(&self) -> &P {
        &self.policy
    }

    /// Direct input to the active policy. A subsequent failure quarantines
    /// that policy. Use [Candidate::apply] for a rejectable reload.
    pub fn configure(&mut self, settings: P::Settings) {
        if self.settings != settings {
            self.settings = settings;
            self.dirty = true;
        }
    }

    pub fn push(&mut self, event: Event<P::Command, P::Placement>) -> Result<bool, Error> {
        let initialization = self.initialize();
        let mut old_window = None;
        let change = match &event {
            Event::Change(change) => Some(*change),
            Event::OpenWith(window, _) => Some(Change::Open(*window)),
            _ => None,
        };
        let lifecycle = change.is_some_and(|c| !matches!(c, Change::Update(_)));
        if let Some(change) = change {
            if let Change::Close(id) | Change::Update(Window { id, .. }) = &change {
                old_window = self.live().window(*id).copied();
            }
            match self.inventory.apply(change) {
                Err(e) => {
                    self.failed = true;
                    return Err(Error::Invalid(e));
                }
                Ok(false) if !self.failed => return Ok(false),
                _ => {}
            }
        }
        initialization?;
        if self.failed {
            return Err(Error::Failed);
        }
        // Bars can ask for what is gone by now, and apps for the impossible.
        let can = self.policy.abilities();
        let sensible = match event {
            Event::Workspace(output, number) => {
                let mut known = self.decisions().workspaces().iter();
                known.any(|w| w.key() == (output.0, number))
            }
            Event::Maximize(id, _) => can.maximize && self.live().window(id).is_some(),
            Event::Minimize(id) => can.minimize && self.live().window(id).is_some(),
            _ => true,
        };
        if !sensible {
            return Ok(false);
        }
        let view = View {
            live: self.inventory.live(),
            previous: self.inventory.decisions(),
            settings: &self.settings,
            dirty: self.dirty,
            old_window,
        };
        #[cfg(feature = "count-calls")]
        super::CALLS.with(|c| {
            let (u, p) = c.get();
            c.set((u + 1, p));
        });
        match self.policy.update(view, event) {
            Ok(changed) => {
                self.dirty |= changed || lifecycle;
                Ok(changed || lifecycle)
            }
            Err(e) => {
                self.failed = true;
                Err(Error::Policy(e))
            }
        }
    }

    pub fn finish(&mut self) -> Result<&Decisions, Error> {
        if self.failed {
            return Err(Error::Failed);
        }
        self.initialize()?;
        if !self.dirty {
            return Ok(self.decisions());
        }
        self.failed = true;
        let out = &mut self.proposal;
        out.reset(self.inventory.live.windows.len());
        let view = View {
            live: self.inventory.live(),
            previous: self.inventory.decisions(),
            settings: &self.settings,
            dirty: self.dirty,
            old_window: None,
        };
        #[cfg(feature = "count-calls")]
        super::CALLS.with(|c| {
            let (u, p) = c.get();
            c.set((u, p + 1));
        });
        self.policy.propose(view, out).map_err(Error::Policy)?;
        if let Some(e) = out.invalid.take() {
            return Err(Error::Invalid(e));
        }
        // A complete batch already in live order needs no scatter or
        // duplicate bitmap. Recycle the previous buffer for the next batch.
        let inventory = &mut self.inventory;
        let windows = inventory.live.windows();
        let ordered = out.targets.len() == windows.len()
            && out.targets.iter().zip(windows).all(|(t, w)| t.id() == w.id);
        if ordered {
            std::mem::swap(&mut inventory.scratch, &mut out.targets);
        } else {
            inventory
                .stage(&out.targets, out.hide_rest)
                .map_err(Error::Invalid)?;
        }
        inventory
            .commit(
                out.replace_stack.then_some(&out.stack),
                out.active,
                out.focus,
                &mut out.workspaces,
            )
            .map_err(Error::Invalid)?;
        if ordered {
            std::mem::swap(&mut inventory.scratch, &mut out.targets);
        }
        if out.raise_focus
            && let Some(id) = out.focus
        {
            let order = &mut self.inventory.accepted.stack;
            if let Some(pos) = order.iter().rposition(|&w| w == id) {
                order[pos..].rotate_left(1);
            }
        }
        self.dirty = false;
        self.failed = false;
        Ok(self.decisions())
    }

    /// Consume all facts even if an earlier update fails.
    pub fn dispatch(
        &mut self,
        events: impl IntoIterator<Item = Event<P::Command, P::Placement>>,
    ) -> Result<&Decisions, Error> {
        let mut error = None;
        for event in events {
            if let Err(e) = self.push(event) {
                error.get_or_insert(e);
            }
        }
        if let Some(e) = error {
            return Err(e);
        }
        self.finish()
    }
}

impl<P: Policy + Default> Default for Engine<P>
where
    P::Settings: Default,
{
    fn default() -> Self {
        Self::new(P::default(), P::Settings::default())
    }
}

/// Typed settings and the complete host bundle (bindings, callbacks, etc.).
/// Resolve names and validate external inputs before construction. No live
/// state is captured until the host finishes its old batch and commits.
pub struct Candidate<P: Policy, B> {
    settings: P::Settings,
    bundle: B,
}

impl<P: Policy, B> Candidate<P, B> {
    pub fn new(settings: P::Settings, bundle: B) -> Self {
        Self { settings, bundle }
    }

    fn ready<Q: Policy>(active: &Engine<Q>) -> Result<(), Error> {
        if active.failed {
            Err(Error::Failed)
        } else if active.dirty || !active.initialized {
            Err(Error::Pending)
        } else {
            Ok(())
        }
    }

    /// Update the same implementation. Clone must isolate private state.
    /// Only a settings change requires a trial layout. On success return
    /// whether targets were recalculated and the previous bundle so its
    /// owner can drain deferred notifications after publication.
    pub fn apply(self, active: &mut Engine<P>, bundle: &mut B) -> Result<(bool, B), Error>
    where
        P: Clone,
    {
        self.apply_with(active, bundle, |p, _, _| Ok(p.clone()))
    }

    /// Like apply, with a fallible, isolated copy for policies that cannot
    /// clone their runtime. The copy must be ready to propose immediately.
    pub fn apply_with(
        self,
        active: &mut Engine<P>,
        bundle: &mut B,
        copy: impl FnOnce(&P, &Live, &P::Settings) -> Result<P, Error>,
    ) -> Result<(bool, B), Error> {
        Self::ready(active)?;
        let changed = self.settings != active.settings;
        if changed {
            let inventory = Inventory {
                live: active.live().clone(),
                accepted: active.decisions().clone(),
                committed: active.inventory.committed,
                ..Inventory::default()
            };
            let policy = copy(&active.policy, &inventory.live, &self.settings)?;
            let mut trial = Engine::from_inventory(policy, self.settings, inventory);
            trial.past = active.past.clone();
            trial.initialized = true;
            trial.dirty = true;
            trial.finish()?;
            *active = trial;
        }
        Ok((changed, std::mem::replace(bundle, self.bundle)))
    }

    /// Build a different policy at the commit boundary. Publish the returned
    /// pair together before accepting more events. No old targets can leak
    /// through omissions in the first proposal.
    pub fn switch<Q: Policy>(self, active: &Engine<Q>, policy: P) -> Result<(Engine<P>, B), Error> {
        Self::ready(active)?;
        let mut inventory = Inventory {
            live: active.live().clone(),
            ..Inventory::default()
        };
        for w in inventory.live.windows() {
            inventory.accepted.targets.push(Target::Hidden(w.id));
            inventory.accepted.stack.push(w.id);
        }
        let homes = active.policy.homes();
        let past = active.past.after(active.live(), active.decisions(), homes);
        let mut trial = Engine::from_inventory(policy, self.settings, inventory);
        trial.past = past;
        trial.dirty = true;
        if let Some(id) = active.decisions().focus() {
            // It may have had its workspace before the policy in use.
            trial.push(Event::Reveal(id))?;
        }
        trial.finish()?;
        Ok((trial, self.bundle))
    }
}
