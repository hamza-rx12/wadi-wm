//! What survives a failed WM. The host keeps the state it last accepted
//! without reading it, and the exact changes that came after.
use super::{
    Active, Input, Runner,
    wire::{Message, Snapshot},
};
use crate::config::{Event as Notification, WindowInfo};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
use wadi::{
    layout::WindowId,
    wm::{
        Change, Decisions, Event, Inventory, Live,
        state::{Reader, put},
    },
};

/// A failure this soon after a restart means that the restart did not help.
const PROBATION: Duration = Duration::from_secs(60);
/// A dead WM is replaced at once, so only a stopped one collects this many.
const JOURNAL: usize = 256;
/// Names and titles to send. Clients choose them, so they must never fill
/// the packet. Observers go without the rest.
const TEXT: usize = 16 * 1024;

/// How the state changed since the runner last reported it.
#[derive(Debug, Default, Serialize, Deserialize)]
pub enum State {
    #[default]
    Same,
    Saved(Vec<u8>),
    /// This WM has none, or more than the host keeps.
    None,
}

/// The facts and the decision at one moment, with the state behind it.
#[derive(Serialize, Deserialize)]
pub struct Restore {
    facts: Vec<Message>,
    decisions: Snapshot,
    state: Option<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restart {
    /// The same configuration, continuing from the saved state.
    Same,
    /// Built-in scrolling with default settings and a fresh arrangement.
    Defaults,
}

/// Two failures in quick succession lead to the defaults, a third stops.
#[derive(Default)]
pub struct Restarts {
    last: Option<Instant>,
    pub defaults: bool,
}
impl Restarts {
    pub fn next(&mut self, now: Instant) -> Option<Restart> {
        let soon = self
            .last
            .is_some_and(|at| now.duration_since(at) < PROBATION);
        let next = match (soon, self.defaults) {
            (false, _) => Restart::Same,
            (true, false) => Restart::Defaults,
            (true, true) => return None,
        };
        self.last = Some(now);
        Some(next)
    }
    pub fn requested(&mut self, now: Instant) {
        self.last = Some(now);
    }
}

#[derive(Default)]
pub struct Checkpoint {
    state: Option<Vec<u8>>,
    pending: State,
    // Copied only when a fact changes. Focus and motion never touch it.
    base: Option<(Live, Decisions)>,
    journal: Vec<Input>,
    windows: BTreeMap<WindowId, WindowInfo>,
}
impl Checkpoint {
    /// Call before the inventory changes.
    pub fn record(&mut self, inventory: &Inventory, event: &Input) {
        match event {
            Input::Open(w, info) => {
                self.windows.insert(w.id, (**info).clone());
            }
            Input::Change(Change::Close(id)) => {
                self.windows.remove(id);
            }
            Input::Change(_) => {}
            _ => return,
        }
        if self.state.is_none() {
            return;
        }
        if self.journal.len() == JOURNAL {
            self.forget();
            return;
        }
        if self.base.is_none() {
            self.base = Some((inventory.live().clone(), inventory.decisions().clone()));
        }
        self.journal.push(event.clone());
    }
    /// Reports arrive in order, but only an accepted one matches the facts.
    pub fn report(&mut self, state: State) {
        if !matches!(state, State::Same) {
            self.pending = state;
        }
    }
    pub fn accept(&mut self) {
        match std::mem::take(&mut self.pending) {
            State::Same => {}
            State::Saved(bytes) => self.state = Some(bytes),
            State::None => self.state = None,
        }
        self.base = None;
        self.journal.clear();
    }
    /// Unaccepted reports of a WM that is gone.
    pub fn abandon(&mut self) {
        self.pending = State::Same;
    }
    pub fn forget(&mut self) {
        self.state = None;
        self.base = None;
        self.journal.clear();
    }
    /// The moment to restore and the changes to replay after it.
    pub fn restore(&self, inventory: &Inventory) -> Result<(Restore, Vec<Input>), String> {
        let (live, decisions) = match &self.base {
            Some((live, decisions)) => (live, decisions),
            None => (inventory.live(), inventory.decisions()),
        };
        let outputs = live.outputs().iter().map(|&o| Change::Connect(o));
        let mut text = 0;
        let windows = live.windows().iter().map(|&w| {
            let info = self.windows.get(&w.id).filter(|info| {
                let size = |s: &Option<String>| s.as_ref().map_or(0, String::len);
                text += size(&info.app_id) + size(&info.title);
                text <= TEXT
            });
            match info {
                Some(info) => Input::Open(w, Box::new(info.clone())),
                None => Input::Change(Change::Open(w)),
            }
        });
        let facts = outputs
            .map(Input::Change)
            .chain(windows)
            .map(Message::encode)
            .collect::<Result<_, _>>()?;
        let restore = Restore {
            facts,
            decisions: Snapshot::encode(decisions, None)?,
            state: self.state.clone(),
        };
        Ok((restore, self.journal.clone()))
    }
}

fn save(active: &Active, out: &mut Vec<u8>) -> bool {
    match active {
        Active::Native(w) => {
            put(out, 0);
            w.save(out)
        }
        Active::Float(w) => {
            put(out, 1);
            w.save(out)
        }
        Active::Lua(w) => {
            put(out, 2);
            w.save(out)
        }
    }
}

fn load(active: &mut Active, inventory: Inventory, state: &[u8]) -> Result<(), String> {
    let kind = Reader::new(state).number();
    let rest = state.get(1..).unwrap_or_default();
    match (active, kind) {
        (Active::Native(w), Some(0)) => w.restore(inventory, rest).map(|_| ()),
        (Active::Float(w), Some(1)) => w.restore(inventory, rest).map(|_| ()),
        (Active::Lua(w), Some(2)) => w.restore(inventory, rest).map(|_| ()),
        _ => return Err("it belongs to another window manager".into()),
    }
    .map_err(|e| format!("{e:?}"))
}

impl Runner {
    /// Compare with the last report, so an unchanged state costs no bytes.
    pub(super) fn report_state(&mut self) {
        self.scratch.clear();
        let kept = save(&self.active, &mut self.scratch);
        if !kept {
            if self.reported.take().is_some() {
                self.state = State::None;
            }
        } else if self.reported.as_ref() != Some(&self.scratch) {
            self.state = State::Saved(self.scratch.clone());
            let old = self.reported.replace(std::mem::take(&mut self.scratch));
            self.scratch = old.unwrap_or_default();
        }
    }

    /// Continue where a failed WM stopped. State that does not fit only
    /// costs the arrangement, never the chosen WM or its settings.
    /// Rules and observers have already seen these windows.
    pub(super) fn resume(&mut self, restore: Restore, defaults: bool) -> Result<(), String> {
        let rebuild = |runner: &mut Self| -> Result<Inventory, String> {
            let mut inventory = Inventory::default();
            for fact in &restore.facts {
                let change = match fact.decode()? {
                    Input::Open(w, info) => {
                        runner.metadata.insert(w.id, *info);
                        Change::Open(w)
                    }
                    Input::Change(change) => change,
                    _ => return Err("unexpected restore fact".into()),
                };
                inventory.apply(change).map_err(|e| format!("{e:?}"))?;
            }
            Ok(inventory)
        };
        let mut inventory = rebuild(self)?;
        // The host still has this, so report any difference from it.
        self.reported = restore.state.clone();
        let focus = restore.decisions.focus();
        if let Some(state) = &restore.state {
            restore.decisions.publish(&mut inventory)?;
            let result = load(&mut self.active, inventory, state);
            let Err(error) = result else {
                self.announce_focus();
                return Ok(());
            };
            diagnostic!("wadi-nested: starting with a fresh arrangement: {error}");
            // The failed attempt may have left the policy half filled.
            let path = self.path.take();
            let setup = self.config.setup.take();
            let (runner, profile) = Self::open(path.as_deref(), defaults, setup.as_ref())?;
            *self = runner;
            self.profile = Some(profile);
            self.reported = restore.state.clone();
            inventory = rebuild(self)?;
        }
        let live = inventory.live();
        let outputs = live.outputs().iter().map(|&o| Change::Connect(o));
        let windows = live.windows().iter().map(|&w| Change::Open(w));
        for change in outputs.chain(windows) {
            self.active
                .push(Event::Change(change))
                .map_err(|e| format!("{e:?}"))?;
        }
        if let Some(id) = focus {
            self.active
                .push(Event::Focus(id))
                .map_err(|e| format!("{e:?}"))?;
        }
        self.active.finish().map_err(|e| format!("{e:?}"))?;
        self.announce_focus();
        Ok(())
    }

    /// The observers of a new Lua VM have not heard of the current focus.
    fn announce_focus(&mut self) {
        let focus = self.active.decisions().focus();
        self.config.observe(
            Notification::Focus,
            focus.and_then(|id| self.metadata.get(&id).map(|i| (id, i))),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_failures_end_and_a_healthy_run_earns_a_new_attempt() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut r = Restarts::default();
        assert_eq!(r.next(at(0)), Some(Restart::Same));
        assert_eq!(r.next(at(61)), Some(Restart::Same));
        assert_eq!(r.next(at(62)), Some(Restart::Defaults));
        r.defaults = true;
        assert_eq!(r.next(at(63)), None);
        // The defaults also continue from their own state after a long run.
        assert_eq!(r.next(at(200)), Some(Restart::Same));
        assert_eq!(r.next(at(201)), None);
        r.requested(at(300));
        assert_eq!(r.next(at(301)), None);
    }

    #[test]
    fn a_restart_keeps_a_switched_setup_even_without_its_arrangement() {
        use crate::{
            input::Key,
            wm::{Manager, Shortcut},
        };
        let root = std::env::temp_dir().join(format!("wadi-restore-{}", std::process::id()));
        for (name, text) in [
            (
                "init.lua",
                "w.setup('one') w.bind('F2', w.switch_setup('two'))",
            ),
            ("setups/one/init.lua", ""),
            ("setups/two/init.lua", ""),
        ] {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, format!("local w = require('wadi') {text}")).unwrap();
        }
        let mut manager = Manager::new(true, Some(&root.join("init.lua"))).unwrap();
        let Shortcut::Policy(id) = manager.keys[&Key::parse("F2").unwrap()].shortcut else {
            panic!()
        };
        manager.dispatch(Input::Binding(id)).unwrap();
        let running = |m: &Manager| m.setup.as_ref().map(|s| s.running.clone());
        assert_eq!(running(&manager).as_deref(), Some("two"));
        for state in [None, Some(vec![255; 9])] {
            manager.checkpoint.state = state;
            assert!(manager.recover(true, Restart::Same).unwrap());
            assert_eq!(running(&manager).as_deref(), Some("two"));
        }
        manager.recover(true, Restart::Defaults).unwrap();
        assert_eq!(running(&manager), None);
        std::fs::remove_dir_all(root).unwrap();
    }
}
