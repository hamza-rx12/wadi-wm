//! Shared policy execution. The host owns bindings and live protocol facts.
//! The selected engine sees only semantic actions and ordered changes.
mod ipc;
mod wire;

use crate::{
    active::{self, Active},
    config::Config,
    input::{Action, Key},
};
use serde::{Deserialize, Serialize};
use wadi::{
    desktop::DragKind,
    layout::{Slot, WindowId},
    wm::{Change, Event},
};
use wire::Snapshot;

#[derive(Clone, Copy, Debug)]
pub enum Input {
    Change(Change),
    Focus(WindowId),
    Binding(u32),
    BeginDrag {
        sample: Slot,
        moving: bool,
        kind: DragKind,
    },
    Drag {
        id: WindowId,
        delta: (i32, i32),
    },
    EndDrag(WindowId),
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Shortcut {
    Close,
    Stop,
    Policy(u32),
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Chord(u32, bool, bool, bool, bool);
impl From<Key> for Chord {
    fn from(k: Key) -> Self {
        Self(k.symbol, k.logo, k.shift, k.alt, k.ctrl)
    }
}
impl From<Chord> for Key {
    fn from(c: Chord) -> Self {
        Self {
            symbol: c.0,
            logo: c.1,
            shift: c.2,
            alt: c.3,
            ctrl: c.4,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Profile {
    keys: Vec<(Chord, Shortcut)>,
    move_window: Option<Chord>,
    resize: Option<Chord>,
}

struct Runner {
    active: Active,
    actions: Vec<Event<active::Action, wadi::desktop::Placement>>,
    drag: Option<WindowId>,
}

impl Runner {
    fn new(mut config: Config) -> (Self, Profile) {
        let active = Active::new(&mut config);
        let mut actions = Vec::new();
        let mut keys = Vec::new();
        for (key, action) in config.keys {
            let event = match action {
                Action::Close => {
                    keys.push((key.into(), Shortcut::Close));
                    continue;
                }
                Action::Stop => {
                    keys.push((key.into(), Shortcut::Stop));
                    continue;
                }
                Action::Navigate(d) => Event::Navigate(d),
                Action::Focus(id) => Event::Focus(id),
                Action::Scroll(c) => Event::Command(active::Action::Scroll(c)),
                Action::Float(c) => Event::Command(active::Action::Float(c)),
                Action::Lua(i) => Event::Command(active::Action::Lua(i)),
                _ => continue,
            };
            keys.push((key.into(), Shortcut::Policy(actions.len() as u32)));
            actions.push(event);
        }
        (
            Self {
                active,
                actions,
                drag: None,
            },
            Profile {
                keys,
                move_window: config.mouse.move_window.map(Into::into),
                resize: config.mouse.resize.map(Into::into),
            },
        )
    }
    fn apply(&mut self, batch: &[Input]) -> Result<&wadi::wm::Decisions, String> {
        for &input in batch {
            let event = match input {
                Input::Change(c) => Event::Change(c),
                Input::Focus(id) => Event::Focus(id),
                Input::Binding(i) => *self.actions.get(i as usize).ok_or("unknown action")?,
                Input::BeginDrag {
                    sample,
                    moving,
                    kind,
                } => {
                    self.drag = Some(sample.id);
                    Event::BeginDrag {
                        sample,
                        moving,
                        kind,
                    }
                }
                Input::Drag { id, delta } => Event::Drag { id, delta },
                Input::EndDrag(id) => {
                    self.drag = None;
                    Event::EndDrag(id)
                }
            };
            self.active.push(event).map_err(|e| format!("{e:?}"))?;
        }
        self.active.finish().map_err(|e| format!("{e:?}"))?;
        self.drag = self.drag.filter(|&id| self.active.dragging(id));
        Ok(self.active.decisions())
    }
}

pub use ipc::serve;
use std::{collections::BTreeMap, os::unix::net::UnixDatagram, path::Path, process::Child};
use wadi::wm::{Decisions, Inventory, Live};

enum Backend {
    Embedded(Box<Runner>),
    Ipc(ipc::Worker),
    Stopped,
}

pub struct Manager {
    backend: Backend,
    pub completed: Option<(u64, bool)>,
    inventory: Inventory,
    pub keys: BTreeMap<Key, Shortcut>,
    pub move_window: Option<Key>,
    pub resize: Option<Key>,
    drag: Option<WindowId>,
}

impl Manager {
    pub fn new(embedded: bool, path: Option<&Path>) -> crate::Result<Self> {
        let mut manager = Self {
            backend: Backend::Stopped,
            completed: None,
            inventory: Inventory::default(),
            keys: BTreeMap::new(),
            move_window: None,
            resize: None,
            drag: None,
        };
        manager.start(embedded, path, false)?;
        Ok(manager)
    }
    fn install(&mut self, profile: Profile) {
        self.keys = profile
            .keys
            .into_iter()
            .map(|(k, v)| (k.into(), v))
            .collect();
        self.move_window = profile.move_window.map(Into::into);
        self.resize = profile.resize.map(Into::into);
    }
    fn start(&mut self, embedded: bool, path: Option<&Path>, defaults: bool) -> crate::Result<()> {
        if embedded {
            let config = if defaults {
                Config::default()
            } else {
                Config::load(path)?
            };
            let (runner, profile) = Runner::new(config);
            self.install(profile);
            self.backend = Backend::Embedded(Box::new(runner));
        } else {
            self.backend = Backend::Ipc(ipc::Worker::start(path, defaults)?);
        }
        Ok(())
    }
    pub fn live(&self) -> &Live {
        self.inventory.live()
    }
    pub fn decisions(&self) -> &Decisions {
        self.inventory.decisions()
    }
    pub fn socket(&self) -> Option<&UnixDatagram> {
        if let Backend::Ipc(w) = &self.backend {
            Some(w.socket())
        } else {
            None
        }
    }
    #[cfg(feature = "nested-fixture")]
    pub fn status(&self) -> (u64, usize, bool) {
        match &self.backend {
            Backend::Ipc(w) => w.status(),
            _ => (0, 0, false),
        }
    }
    pub fn fence(&self) -> Option<u64> {
        match &self.backend {
            Backend::Ipc(worker) => worker.fence(),
            _ => None,
        }
    }
    pub fn busy(&self) -> bool {
        matches!(&self.backend, Backend::Ipc(w) if w.busy())
    }
    pub fn dragging(&self, id: WindowId) -> bool {
        self.busy() || self.drag == Some(id)
    }
    pub fn stop(&mut self) -> Option<Child> {
        self.drag = None;
        self.keys.clear();
        self.move_window = None;
        self.resize = None;
        self.completed = None;
        if let Backend::Ipc(mut w) = std::mem::replace(&mut self.backend, Backend::Stopped) {
            w.terminate()
        } else {
            None
        }
    }
    pub fn dispatch(&mut self, event: Input) -> Result<bool, String> {
        if let Input::Change(change) = event {
            self.inventory.apply(change).map_err(|e| format!("{e:?}"))?;
        }
        match &mut self.backend {
            Backend::Ipc(w) => {
                w.submit(event)?;
                Ok(false)
            }
            Backend::Embedded(runner) => {
                let d = runner.apply(&[event])?;
                self.inventory
                    .publish(d.targets(), Some(d.stack()), d.active(), d.focus())
                    .map_err(|e| format!("{e:?}"))?;
                self.drag = runner.drag;
                Ok(true)
            }
            Backend::Stopped => Ok(false),
        }
    }
    pub fn receive(&mut self) -> Result<bool, String> {
        let Backend::Ipc(w) = &mut self.backend else {
            return Ok(false);
        };
        let Some((reply, obsolete)) = w.receive()? else {
            return Ok(false);
        };
        if let Some(profile) = reply.profile {
            if reply.stamp.sequence != 1 {
                return Err("unexpected WM bindings".into());
            }
            self.install(profile);
        }
        let snapshot = reply.result?;
        self.completed = Some((reply.stamp.sequence, obsolete));
        if obsolete {
            return Ok(false);
        }
        let drag = snapshot.drag.map(WindowId);
        snapshot.publish(&mut self.inventory)?;
        self.drag = drag;
        Ok(true)
    }
    pub fn recover(&mut self, embedded: bool) -> crate::Result<bool> {
        self.start(embedded, None, true)?;
        let batch: Vec<_> = self
            .live()
            .outputs()
            .iter()
            .copied()
            .map(Change::Connect)
            .chain(self.live().windows().iter().copied().map(Change::Open))
            .map(Input::Change)
            .collect();
        match &mut self.backend {
            Backend::Ipc(w) => {
                w.send(&batch)?;
                Ok(false)
            }
            Backend::Embedded(runner) => {
                let d = runner.apply(&batch)?;
                self.inventory
                    .publish(d.targets(), Some(d.stack()), d.active(), d.focus())
                    .map_err(|e| format!("{e:?}"))?;
                Ok(true)
            }
            Backend::Stopped => Err("manager unavailable".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn embedded_and_recovered_managers_have_no_transport() {
        let mut manager =
            Manager::new(true, Some(Path::new("examples/floating-rust.lua"))).unwrap();
        assert!(manager.socket().is_none());
        assert!(manager.stop().is_none());
        assert!(manager.recover(true).unwrap());
        assert!(manager.socket().is_none());
        assert!(matches!(manager.backend, Backend::Embedded(_)));
    }
}
