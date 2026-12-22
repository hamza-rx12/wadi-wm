//! A separately owned, capability-limited Lua VM for one local WM.
mod decision;
mod encode;
mod schema;
#[cfg(test)]
mod tests;

use super::script::{base_vm, budget};
use mlua::{Error, Function, Lua, Result, StdLib, Table, Value, chunk::ChunkMode};
use std::{ops::RangeInclusive, path::Path};
use wadi::{
    layout::WindowId,
    wm::{
        Event, Live, Policy, Proposal, View,
        descriptor::{Definition, Options},
    },
};

// Large Lua error strings can otherwise fill a log pipe during recovery.
pub(super) fn diagnostic_text(error: Error) -> String {
    let mut message = match error {
        Error::RuntimeError(message) => message,
        other => other.to_string(),
    };
    if message.len() > 1024 {
        message.truncate(message.floor_char_boundary(1024));
        message.push('…');
    }
    message
}

fn text(value: Value) -> Result<String> {
    if let Value::String(s) = value
        && s.as_bytes().len() <= 256
    {
        return Ok(s.to_str()?.to_owned());
    }
    Err(Error::runtime("expected UTF-8 string up to 256 bytes"))
}

fn keys(t: &Table, allowed: &[&str]) -> Result<()> {
    for key in t.pairs::<Value, Value>() {
        let (Value::String(name), _) = key? else {
            return Err(Error::runtime("expected a string field name"));
        };
        if !allowed.iter().any(|key| name.as_bytes() == key.as_bytes()) {
            return Err(Error::runtime(format!(
                "unknown field {}",
                text(Value::String(name))?
            )));
        }
    }
    Ok(())
}

// A raw length alone accepts sparse tables and ignores hash keys.
fn array(t: &Table, limit: usize) -> Result<RangeInclusive<usize>> {
    let len = t.raw_len();
    let range = 1..=len;
    let mut count = 0;
    if len > limit {
        return Err(Error::runtime("policy array exceeds limit"));
    }
    for pair in t.pairs::<Value, Value>() {
        if !pair?
            .0
            .as_integer()
            .and_then(|n| usize::try_from(n).ok())
            .is_some_and(|i| range.contains(&i))
        {
            return Err(Error::runtime("expected dense policy array"));
        }
        count += 1;
    }
    if count != len {
        return Err(Error::runtime("sparse policy array"));
    }
    Ok(range)
}

#[derive(PartialEq)]
pub struct Settings {
    options: Options,
    border: i32,
}

pub struct LuaPolicy {
    pub(super) definition: Definition<usize>,
    initialize: Function,
    update: Function,
    propose: Function,
    lua: Lua,
    stack: Vec<WindowId>,
    drag: Option<WindowId>,
    pub selected: Option<WindowId>,
}

impl LuaPolicy {
    pub(super) fn load(path: &Path) -> Result<Self> {
        let source = super::read_source(path)
            .map_err(Error::external)?
            .ok_or_else(|| Error::runtime("policy file not found"))?;
        Self::parse(path, &source)
    }

    fn parse(path: &Path, source: &str) -> Result<Self> {
        let lua = base_vm(StdLib::NONE)?;
        // Remove base library I/O and dynamic loading before *any* user code.
        for name in [
            "load",
            "loadfile",
            "dofile",
            "print",
            "warn",
            "collectgarbage",
        ] {
            lua.globals().raw_set(name, Value::Nil)?;
        }
        budget(&lua, 1000)?;
        let module: Table = lua
            .load(source)
            .set_mode(ChunkMode::Text)
            .set_name(format!("@{}", path.display()))
            .eval()?;
        keys(&module, &["descriptor", "initialize", "update", "propose"])?;
        Ok(Self {
            definition: schema::definition(module.raw_get("descriptor")?)?,
            initialize: module.raw_get("initialize")?,
            update: module.raw_get("update")?,
            propose: module.raw_get("propose")?,
            lua,
            stack: Vec::new(),
            drag: None,
            selected: None,
        })
    }

    pub(super) fn settings(&self, table: Table, border: i32) -> Result<Settings> {
        let d = self.definition.schema();
        let input = schema::options(d.id(), d.fields(), table)?;
        Ok(Settings {
            options: d.validate(&input).map_err(Error::runtime)?,
            border,
        })
    }

    pub fn dragging(&self, id: WindowId) -> bool {
        self.drag == Some(id)
    }

    fn run<T>(
        &mut self,
        phase: &'static str,
        call: impl FnOnce(&mut Self) -> Result<T>,
    ) -> std::result::Result<T, &'static str> {
        budget(&self.lua, 100)
            .and_then(|()| call(self))
            .map_err(|error| {
                diagnostic!(
                    "wadi: Lua policy {} {phase}: {}",
                    self.definition.schema().id(),
                    diagnostic_text(error)
                );
                phase
            })
    }
}

impl Policy for LuaPolicy {
    type Command = usize;
    type Placement = ();
    type Settings = Settings;

    fn initialize(
        &mut self,
        live: &Live,
        settings: &Settings,
    ) -> std::result::Result<(), &'static str> {
        self.run("initialize", |p| {
            p.initialize.call((
                encode::live(&p.lua, live)?,
                encode::settings(&p.lua, settings)?,
            ))
        })
    }

    fn update(
        &mut self,
        view: View<'_, Settings>,
        event: Event<usize>,
    ) -> std::result::Result<bool, &'static str> {
        self.run("update", |p| {
            let input = encode::event(&p.lua, event, p.definition.schema().actions())?;
            let (changed, selection, drag): (Value, Option<Value>, Value) =
                p.update.call((encode::view(&p.lua, &view)?, input))?;
            let changed = changed
                .as_boolean()
                .ok_or_else(|| Error::runtime("update must return a boolean"))?;
            let selection = selection.map(decision::id).transpose()?.map(WindowId);
            if selection.is_some_and(|id| view.live.window(id).is_none()) {
                return Err(Error::runtime("unknown selected window"));
            }
            if changed || selection.is_some() {
                // Never redirect a queued close to an unconfirmed selection.
                p.selected = selection;
            }
            // Accepting an already focused grab need not dirty the layout.
            // Only the host can initiate a grab, and it chooses the ID.
            match (event, drag) {
                (Event::BeginDrag { sample, .. }, Value::Boolean(true)) => p.drag = Some(sample.id),
                (_, Value::Boolean(false)) | (Event::EndDrag(_), Value::Nil) => p.drag = None,
                (_, Value::Nil) => {}
                _ => {
                    return Err(Error::runtime(
                        "expected drag cancellation or begin_drag acceptance",
                    ));
                }
            }
            p.drag = p.drag.filter(|id| view.live.window(*id).is_some());
            Ok(changed)
        })
    }

    fn propose(
        &mut self,
        view: View<'_, Settings>,
        out: &mut Proposal,
    ) -> std::result::Result<(), &'static str> {
        self.run("propose", |p| {
            let result = p.propose.call(encode::view(&p.lua, &view)?)?;
            decision::decode(result, view.live, out, &mut p.stack)?;
            p.selected = out.focus;
            Ok(())
        })
    }
}
