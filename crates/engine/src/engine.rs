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

/// Semantic inputs. A WM with no extra commands can use `C = ()`.
#[derive(Debug, Clone, Copy)]
pub enum Event<C, Placement = ()> {
    /// Open after the host has compiled the initial metadata batch.
    OpenWith(Window, Placement),
    /// The mouse wants to move or resize a window. The engine asks for a decision,
    /// which accepts with [Decision::grab]. A grab uses the last submitted sample
    /// and cumulative logical deltas.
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
    /// WM can refuse, for example a window that cannot grow.
    Maximize(WindowId, bool),
    /// Put a window away until it is revealed.
    Minimize(WindowId),
    /// Show a [Group] that the last decision reported, and go there.
    Workspace(OutputId, u32),
    Navigate(Direction),
    Command(C),
}

/// Wadi prints these names too, as it does with [Invalid].
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Invalid(Invalid),
    /// The WM gave up.
    Policy(&'static str),
    Failed,
    /// A candidate cannot displace an unfinished batch.
    Pending,
}

/// Facts after the current change, plus the previous window on update/close.
/// Prior targets are safe to reuse for relative edits only while clean.
pub struct Now<'a, S> {
    pub live: &'a Live,
    pub previous: &'a Accepted,
    pub settings: &'a S,
    pub dirty: bool,
    pub old_window: Option<Window>,
}

/// A window manager. It alone owns its private grouping and selection.
/// Initialization rebuilds from all current facts. Each ordered update returns
/// whether it needs a new decision. Settings changes also trigger one.
pub trait Wm {
    type Command;
    type Placement;
    type Settings: PartialEq;
    /// Begin with these facts. A WM with groups leaves each window where the
    /// `past` has it.
    fn initialize(
        &mut self,
        live: &Live,
        past: &Past,
        settings: &Self::Settings,
    ) -> Result<(), &'static str>;
    fn update(
        &mut self,
        now: Now<'_, Self::Settings>,
        event: Event<Self::Command, Self::Placement>,
    ) -> Result<bool, &'static str>;
    fn decide(
        &mut self,
        now: Now<'_, Self::Settings>,
        out: &mut Decision,
    ) -> Result<(), &'static str>;

    /// The group of each window, for another WM that takes over. It may still
    /// be refused, so change nothing. Empty without groups.
    fn homes(&self) -> Vec<Home> {
        Vec::new()
    }

    /// Append everything a fresh WM needs to continue from here. Leave out
    /// active grabs, which end with the process. Called after each accepted
    /// batch, so keep it cheap. Return false to start over instead.
    fn save(&self, _out: &mut Vec<u8>) -> bool {
        false
    }

    /// Replaces `initialize` on a fresh WM. `live` holds the facts from the
    /// moment of saving. Refuse state that does not match them exactly. Later
    /// changes arrive through `update`.
    fn restore(
        &mut self,
        _state: &[u8],
        _live: &Live,
        _settings: &Self::Settings,
    ) -> Result<(), &'static str> {
        Err("policy does not restore state")
    }
}

/// Reused, bounded output for a single decision. By default omitted targets
/// and stack order are retained. Set active output, focus, grab and groups each
/// time.
#[derive(Default)]
pub struct Decision {
    pub active: Option<OutputId>,
    pub focus: Option<WindowId>,
    /// Let the mouse hold the window of the last [Event::BeginDrag], which needs the
    /// focus for it. Without this a grab ends and never comes back, so say it in
    /// every decision until [Event::EndDrag]. It means nothing when no grab is open.
    /// If the focus is elsewhere, the grab ends without an [Event::EndDrag].
    pub grab: bool,
    pub hide_rest: bool,
    /// Raise the validated focus after any explicit restacking.
    pub raise_focus: bool,
    targets: Vec<Target>,
    stack: Vec<WindowId>,
    groups: Vec<Group>,
    replace_stack: bool,
    limit: usize,
    invalid: Option<Invalid>,
}

impl Decision {
    fn reset(&mut self, limit: usize) {
        *self = Self {
            targets: std::mem::take(&mut self.targets),
            stack: std::mem::take(&mut self.stack),
            groups: std::mem::take(&mut self.groups),
            limit,
            ..Self::default()
        };
        self.targets.clear();
        self.stack.clear();
        self.groups.clear();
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
    pub fn group(&mut self, group: Group) {
        if self.groups.len() == Group::LIMIT {
            self.invalid = Some(Invalid::TooManyWorkspaces);
        } else {
            self.groups.push(group);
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
/// the inventory to initialize a fresh WM. Never resume a failed one.
///
/// This complete WM shows one window at a time and hides the others.
///
/// ```
/// use wadi_engine::*;
///
/// #[derive(Default)]
/// struct OneAtATime { chosen: Option<WindowId> }
///
/// impl Wm for OneAtATime {
///     type Command = ();
///     type Placement = ();
///     type Settings = ();
///
///     fn initialize(&mut self, live: &Live, _: &Past, _: &()) -> Result<(), &'static str> {
///         self.chosen = live.windows().last().map(|w| w.id);
///         Ok(())
///     }
///
///     fn update(&mut self, now: Now<()>, event: Event<()>) -> Result<bool, &'static str> {
///         match event {
///             Event::Focus(id) | Event::Reveal(id) => self.chosen = Some(id),
///             Event::Change(Change::Open(w)) => self.chosen = Some(w.id),
///             Event::Change(Change::Close(id)) if self.chosen == Some(id) => {
///                 self.chosen = now.live.windows().last().map(|w| w.id);
///             }
///             _ => return Ok(false),
///         }
///         Ok(true)
///     }
///
///     fn decide(&mut self, now: Now<()>, out: &mut Decision) -> Result<(), &'static str> {
///         out.hide_rest = true;
///         let Some(Output { id, usable: Some(area), .. }) = now.live.outputs().first() else {
///             return Ok(());
///         };
///         out.active = Some(*id);
///         if let Some(w) = self.chosen.and_then(|id| now.live.window(id)) {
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
pub struct Engine<W: Wm> {
    inventory: Inventory,
    wm: W,
    settings: W::Settings,
    can: Abilities,
    decision: Decision,
    past: Past,
    /// The mouse holds this window, or asks to.
    held: Option<WindowId>,
    dirty: bool,
    failed: bool,
    initialized: bool,
}

impl<W: Wm> Engine<W> {
    /// Begin empty. Initialization is fallible and leaves the inventory
    /// available even on error. Use `from_inventory` for existing clients.
    pub fn new(wm: W, settings: W::Settings) -> Self {
        Self::from_inventory(wm, settings, Inventory::default())
    }

    pub fn from_inventory(wm: W, settings: W::Settings, inventory: Inventory) -> Self {
        Self {
            inventory,
            wm,
            settings,
            can: Abilities::default(),
            decision: Decision::default(),
            past: Past::default(),
            held: None,
            dirty: false,
            failed: false,
            initialized: false,
        }
    }

    /// What the [definition](super::descriptor::Definition) of this WM says. Without
    /// it, the WM never hears that it should maximize or minimize a window.
    pub fn with_abilities(mut self, can: Abilities) -> Self {
        self.can = can;
        self
    }

    fn initialize(&mut self) -> Result<(), Error> {
        if self.initialized || self.failed {
            return Ok(());
        }
        self.failed = true;
        self.wm
            .initialize(self.inventory.live(), &self.past, &self.settings)
            .map_err(Error::Policy)?;
        self.dirty |= !self.live().windows().is_empty() || !self.live().outputs().is_empty();
        self.initialized = true;
        self.failed = false;
        Ok(())
    }

    /// Continue from state saved by the same kind of WM. The inventory holds
    /// the facts and the decision accepted with it. Discard this engine on
    /// failure, since its WM may be half filled.
    pub fn restore(&mut self, inventory: Inventory, state: &[u8]) -> Result<&Accepted, Error> {
        if self.initialized || self.failed {
            return Err(Error::Failed);
        }
        self.failed = true;
        self.inventory = inventory;
        self.inventory.release();
        self.wm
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
            && self.wm.save(out)
            && out.len() <= super::state::LIMIT
    }

    pub fn live(&self) -> &Live {
        self.inventory.live()
    }
    pub fn accepted(&self) -> &Accepted {
        self.inventory.accepted()
    }
    pub fn into_inventory(self) -> Inventory {
        self.inventory
    }
    pub fn settings(&self) -> &W::Settings {
        &self.settings
    }
    pub fn dirty(&self) -> bool {
        self.dirty
    }
    pub fn failed(&self) -> bool {
        self.failed
    }
    pub fn wm(&self) -> &W {
        &self.wm
    }

    /// Whether another WM or other settings can take over now.
    fn ready(&self) -> Result<(), Error> {
        if self.failed {
            Err(Error::Failed)
        } else if self.dirty || !self.initialized {
            Err(Error::Pending)
        } else {
            Ok(())
        }
    }

    /// For a different WM. This one goes on until the other has made a decision.
    pub fn handover(&self) -> Result<Handover, Error> {
        self.ready()?;
        let homes = self.wm.homes();
        Ok(Handover {
            live: self.live().clone(),
            focus: self.accepted().focus(),
            past: self.past.after(self.live(), self.accepted(), homes),
        })
    }

    /// Direct input to the active WM. A subsequent failure quarantines that WM.
    /// Use [Candidate::apply] for a rejectable reload.
    pub fn configure(&mut self, settings: W::Settings) {
        if self.settings != settings {
            self.settings = settings;
            self.dirty = true;
        }
    }

    pub fn push(&mut self, event: Event<W::Command, W::Placement>) -> Result<bool, Error> {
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
        match &event {
            // One mouse holds one window.
            Event::BeginDrag { sample, .. } => {
                if self.held.is_some() || self.live().window(sample.id).is_none() {
                    return Ok(false);
                }
                self.held = Some(sample.id);
            }
            // The mouse can move on before the host hears that the grab ended.
            Event::Drag { id, .. } if self.held != Some(*id) => return Ok(false),
            Event::EndDrag(id) if self.held == Some(*id) => {
                self.held = None;
                self.inventory.release();
            }
            Event::Change(Change::Close(id)) if self.held == Some(*id) => self.held = None,
            _ => {}
        }
        let asks = matches!(event, Event::BeginDrag { .. });
        // Bars can ask for what is gone by now, and apps for the impossible.
        let can = self.can;
        let sensible = match event {
            Event::Workspace(output, number) => {
                let mut known = self.accepted().groups().iter();
                known.any(|g| g.key() == (output.0, number))
            }
            Event::Maximize(id, _) => can.maximize && self.live().window(id).is_some(),
            Event::Minimize(id) => can.minimize && self.live().window(id).is_some(),
            _ => true,
        };
        if !sensible {
            return Ok(false);
        }
        let now = Now {
            live: self.inventory.live(),
            previous: self.inventory.accepted(),
            settings: &self.settings,
            dirty: self.dirty,
            old_window,
        };
        #[cfg(feature = "count-calls")]
        super::CALLS.with(|c| {
            let (u, p) = c.get();
            c.set((u + 1, p));
        });
        match self.wm.update(now, event) {
            Ok(changed) => {
                let changed = changed || lifecycle || asks;
                self.dirty |= changed;
                Ok(changed)
            }
            Err(e) => {
                self.failed = true;
                Err(Error::Policy(e))
            }
        }
    }

    pub fn finish(&mut self) -> Result<&Accepted, Error> {
        if self.failed {
            return Err(Error::Failed);
        }
        self.initialize()?;
        if self.dirty {
            self.decide()?;
        }
        self.held = self.accepted().grab();
        Ok(self.accepted())
    }

    fn decide(&mut self) -> Result<(), Error> {
        self.failed = true;
        let out = &mut self.decision;
        out.reset(self.inventory.live.windows.len());
        let now = Now {
            live: self.inventory.live(),
            previous: self.inventory.accepted(),
            settings: &self.settings,
            dirty: self.dirty,
            old_window: None,
        };
        #[cfg(feature = "count-calls")]
        super::CALLS.with(|c| {
            let (u, p) = c.get();
            c.set((u, p + 1));
        });
        self.wm.decide(now, out).map_err(Error::Policy)?;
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
        let grab = out.grab && self.held.is_some() && self.held == out.focus;
        inventory
            .commit(
                out.replace_stack.then_some(&out.stack),
                out.active,
                out.focus,
                grab,
                &mut out.groups,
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
        Ok(())
    }

    /// Consume all facts even if an earlier update fails.
    pub fn dispatch(
        &mut self,
        events: impl IntoIterator<Item = Event<W::Command, W::Placement>>,
    ) -> Result<&Accepted, Error> {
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

impl<W: Wm + Default> Default for Engine<W>
where
    W::Settings: Default,
{
    fn default() -> Self {
        Self::new(W::default(), W::Settings::default())
    }
}

/// Typed settings and the complete host bundle (bindings, callbacks, etc.).
/// Resolve names and validate external inputs before construction. No live
/// state is captured until the host finishes its old batch and commits.
pub struct Candidate<W: Wm, B> {
    settings: W::Settings,
    bundle: B,
}

impl<W: Wm, B> Candidate<W, B> {
    pub fn new(settings: W::Settings, bundle: B) -> Self {
        Self { settings, bundle }
    }

    /// Update the same implementation. Clone must isolate private state.
    /// Only a settings change requires a trial layout. On success return
    /// whether targets were recalculated and the previous bundle so its
    /// owner can drain deferred notifications after publication.
    pub fn apply(self, active: &mut Engine<W>, bundle: &mut B) -> Result<(bool, B), Error>
    where
        W: Clone,
    {
        self.apply_with(active, bundle, |p, _, _| Ok(p.clone()))
    }

    /// Like apply, with a fallible, isolated copy for a WM that cannot clone
    /// its runtime. The copy must be ready to decide immediately.
    pub fn apply_with(
        self,
        active: &mut Engine<W>,
        bundle: &mut B,
        copy: impl FnOnce(&W, &Live, &W::Settings) -> Result<W, Error>,
    ) -> Result<(bool, B), Error> {
        active.ready()?;
        let changed = self.settings != active.settings;
        if changed {
            let inventory = Inventory {
                live: active.live().clone(),
                accepted: active.accepted().clone(),
                committed: active.inventory.committed,
                ..Inventory::default()
            };
            let wm = copy(&active.wm, &inventory.live, &self.settings)?;
            let mut trial = Engine::from_inventory(wm, self.settings, inventory);
            trial.can = active.can;
            trial.past = active.past.clone();
            trial.held = active.held;
            trial.initialized = true;
            trial.dirty = true;
            trial.finish()?;
            *active = trial;
        }
        Ok((changed, std::mem::replace(bundle, self.bundle)))
    }

    /// Build a different WM at the commit boundary, see [Handover]. Publish the
    /// returned pair together before accepting more events.
    pub fn switch<Old: Wm>(self, active: &Engine<Old>, wm: W) -> Result<(Engine<W>, B), Error> {
        let engine = active.handover()?.start(wm, self.settings)?;
        Ok((engine, self.bundle))
    }
}

/// What a WM leaves to a different one: the facts, the focus and where the
/// windows belong. It says nothing about the kind of WM that it came from.
pub struct Handover {
    live: Live,
    focus: Option<WindowId>,
    past: Past,
}

impl Handover {
    /// The new WM with its first decision. No old targets can leak through what
    /// that leaves out. A grab ends here. Follow with [Engine::with_abilities].
    pub fn start<W: Wm>(self, wm: W, settings: W::Settings) -> Result<Engine<W>, Error> {
        let mut inventory = Inventory {
            live: self.live,
            ..Inventory::default()
        };
        for w in inventory.live.windows() {
            inventory.accepted.targets.push(Target::Hidden(w.id));
            inventory.accepted.stack.push(w.id);
        }
        let mut engine = Engine::from_inventory(wm, settings, inventory);
        engine.past = self.past;
        engine.dirty = true;
        if let Some(id) = self.focus {
            // It may have had its group before the WM in use.
            engine.push(Event::Reveal(id))?;
        }
        engine.finish()?;
        Ok(engine)
    }
}
