//! Lua observers see snapshots after the Wayland queue has been flushed.
//! They can keep Lua state for later key callbacks, never mutate the desktop.
use super::{
    Config, Tried, WindowInfo, diagnose,
    fault::{Problem, did_you_mean},
    script::budget,
};
use mlua::{Error, Function, Lua, Result};
use std::collections::BTreeMap;
use wadi::layout::WindowId;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Event {
    Open,
    Close,
    Focus,
}

impl Event {
    fn name(self) -> &'static str {
        match self {
            Self::Open => "window_open",
            Self::Close => "window_close",
            Self::Focus => "focus_changed",
        }
    }
}

struct Notification {
    event: Event,
    window: Option<(WindowId, WindowInfo)>,
}

#[derive(Default)]
pub(super) struct Observers {
    handlers: BTreeMap<Event, Function>,
    pending: Vec<Notification>,
}

impl Observers {
    pub fn is_empty(&self) -> bool {
        self.handlers.is_empty()
    }

    pub fn register(&mut self, name: &str, function: Function) -> Result<()> {
        let events = [Event::Open, Event::Close, Event::Focus];
        let event = events
            .into_iter()
            .find(|e| e.name() == name)
            .ok_or_else(|| {
                let near = did_you_mean(name, events.iter().map(|e| e.name()));
                Problem::new(format!("wadi.on has no event {name:?}")).hint(near)
            })?;
        if self.handlers.contains_key(&event) {
            return Err(Error::runtime(format!("duplicate handler for {name:?}")));
        }
        self.handlers.insert(event, function);
        Ok(())
    }

    fn dispatch(&mut self, lua: &Lua, tried: &Tried) {
        for notification in self.pending.drain(..) {
            let event = notification.event;
            if let Some(handler) = self.handlers.get(&event)
                && let Err(error) = notify(lua, handler, notification.window)
            {
                let fault = diagnose::run_time(&error, tried);
                diagnostic!("wadi: {} observer failed: {fault}", event.name());
            }
        }
    }
}

fn notify(lua: &Lua, handler: &Function, window: Option<(WindowId, WindowInfo)>) -> Result<()> {
    budget(lua, 100)?;
    let Some((id, info)) = window else {
        return handler.call(mlua::Nil);
    };
    let table = lua.create_table_with_capacity(0, 4)?;
    table.raw_set("id", id.0)?;
    table.raw_set("app_id", info.app_id)?;
    table.raw_set("title", info.title)?;
    table.raw_set("parent_id", info.parent.map(|id| id.0))?;
    handler.call(table)
}

impl Config {
    pub fn observe(&mut self, event: Event, window: Option<(WindowId, &WindowInfo)>) {
        if let Some(script) = &mut self.script
            && script.observers.handlers.contains_key(&event)
        {
            script.observers.pending.push(Notification {
                event,
                window: window.map(|(id, info)| (id, info.clone())),
            });
        }
    }

    pub fn pending_observers(&self) -> bool {
        self.script
            .as_ref()
            .is_some_and(|s| !s.observers.pending.is_empty())
    }

    pub fn dispatch_observers(&mut self, active: bool) {
        if let Some(script) = &mut self.script
            && !script.observers.pending.is_empty()
        {
            if active {
                script.observers.dispatch(&script.lua, &self.tried);
            } else {
                script.observers.pending.clear();
            }
        }
    }
}
