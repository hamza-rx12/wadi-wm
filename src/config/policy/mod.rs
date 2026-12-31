//! A separately owned, capability-limited Lua VM for one local WM.
#[cfg(feature = "nested-fixture")]
thread_local! {
    pub(crate) static LUA_CALLS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
mod decision;
mod encode;
pub(super) mod schema;
#[cfg(test)]
mod tests;

use super::{
    fault::Problem,
    script::{base_vm, budget},
    sources::Sources,
};
use mlua::{Error, Function, Lua, Result, StdLib, Table, Value, chunk::ChunkMode};
use std::{
    ops::RangeInclusive,
    path::{Path, PathBuf},
};
use wadi::{
    layout::WindowId,
    wm::{
        Abilities, Event, Home, Live, Past, Policy, Proposal, View,
        descriptor::{Definition, Options},
        state::{LIMIT, Reader, put, put_bytes, put_signed},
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
    t.for_each::<Value, Value>(|key, _| {
        let Value::String(name) = key else {
            return Err(Error::runtime("expected a string field name"));
        };
        let bytes = name.as_bytes();
        if !allowed.iter().any(|key| bytes == key.as_bytes()) {
            return Err(Error::runtime(format!(
                "unknown field {}",
                text(Value::String(name))?
            )));
        }
        Ok(())
    })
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
    can: Abilities,
    pub(super) path: PathBuf,
    source: Box<str>,
    state: Option<Table>,
    initialize: Function,
    update: Function,
    propose: Function,
    homes: Option<Function>,
    lua: Lua,
    stack: Vec<WindowId>,
    drag: Option<WindowId>,
    pub selected: Option<WindowId>,
    /// The plugin changed something without telling the selection.
    pub undecided: bool,
    trouble: Trouble,
}

/// The last error of a policy, which can be gone when someone asks.
#[derive(Clone, Default)]
pub struct Trouble(std::rc::Rc<std::cell::RefCell<Option<Error>>>);

impl Trouble {
    /// Only Wadi's own compositor shows it on the screen.
    #[allow(dead_code)]
    pub fn take(&self, tried: &super::Tried) -> Option<super::Fault> {
        let error = self.0.borrow_mut().take()?;
        Some(super::diagnose::run_time(&error, tried))
    }
}

impl LuaPolicy {
    #[allow(dead_code)]
    pub fn trouble(&self) -> Trouble {
        self.trouble.clone()
    }

    pub(super) fn load(path: &Path, sources: &Sources) -> Result<Self> {
        let said = |message: String| Error::from(Problem::new(message));
        let source = sources
            .read(path)
            .map_err(|e| said(format!("{}: {e}", path.display())))?
            .ok_or_else(|| said(format!("{} not found", path.display())))?;
        Self::parse(path, source)
    }

    fn parse(path: &Path, source: impl Into<String>) -> Result<Self> {
        let source = source.into();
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
            .load(&source)
            .set_mode(ChunkMode::Text)
            .set_name(format!("@{}", path.display()))
            .eval()?;
        keys(
            &module,
            &[
                "descriptor",
                "initialize",
                "update",
                "propose",
                "homes",
                "state",
            ],
        )?;
        let (definition, can) = schema::definition(module.raw_get("descriptor")?)?;
        Ok(Self {
            trouble: Trouble::default(),
            definition,
            can,
            path: path.to_owned(),
            source: source.into(),
            state: module.raw_get("state")?,
            initialize: module.raw_get("initialize")?,
            update: module.raw_get("update")?,
            propose: module.raw_get("propose")?,
            homes: module.raw_get("homes")?,
            lua,
            stack: Vec::new(),
            drag: None,
            selected: None,
            undecided: true,
        })
    }

    pub fn same_code(&self, other: &Self) -> bool {
        self.path == other.path
            && self.source == other.source
            && self.definition.schema() == other.definition.schema()
            && self.state.is_some() == other.state.is_some()
    }

    pub fn retains_state(&self) -> bool {
        self.state.is_some()
    }

    // Never execute the running VM to prepare a rejectable candidate.
    // Copy only flat data, without invoking table metamethods or sharing handles.
    pub fn adopt(&mut self, old: &Self) -> std::result::Result<(), &'static str> {
        self.run("adopt", |p| {
            let (Some(from), Some(to)) = (&old.state, &p.state) else {
                return Err(Error::runtime("missing policy state"));
            };
            to.clear()?;
            let scalar = |v| match v {
                Value::Integer(_) | Value::Boolean(_) => Ok(v),
                Value::String(s) if s.as_bytes().len() <= 256 => {
                    Ok(Value::String(p.lua.create_string(s.as_bytes())?))
                }
                _ => Err(Error::runtime(
                    "expected integer, boolean or short string in policy state",
                )),
            };
            for (i, pair) in from.pairs::<Value, Value>().enumerate() {
                if i >= 16384 {
                    return Err(Error::runtime("policy state exceeds 16384 entries"));
                }
                let (k, v) = pair?;
                to.raw_set(scalar(k)?, scalar(v)?)?;
            }
            Ok(())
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
        #[cfg(feature = "nested-fixture")]
        LUA_CALLS.set(LUA_CALLS.get() + 1);
        budget(&self.lua, 100)
            .and_then(|()| call(self))
            .map_err(|error| {
                diagnostic!(
                    "wadi: Lua policy {} {phase}: {}",
                    self.definition.schema().id(),
                    diagnostic_text(error.clone())
                );
                *self.trouble.0.borrow_mut() = Some(error);
                phase
            })
    }
}

impl Policy for LuaPolicy {
    type Command = usize;
    type Placement = ();
    type Settings = Settings;

    fn abilities(&self) -> Abilities {
        self.can
    }

    fn initialize(
        &mut self,
        live: &Live,
        past: &Past,
        settings: &Settings,
    ) -> std::result::Result<(), &'static str> {
        self.run("initialize", |p| {
            p.initialize.call((
                encode::live(&p.lua, live)?,
                encode::settings(&p.lua, settings)?,
                encode::past(&p.lua, past)?,
            ))
        })
    }

    // The one call into a running VM that may still stay in use. A plugin that
    // fails here only loses the workspaces.
    fn homes(&self) -> Vec<Home> {
        let Some(homes) = &self.homes else {
            return Vec::new();
        };
        let result = budget(&self.lua, 100)
            .and_then(|()| homes.call(()))
            .and_then(decision::homes);
        result.unwrap_or_else(|error| {
            diagnostic!(
                "wadi: Lua policy {} homes: {}",
                self.definition.schema().id(),
                diagnostic_text(error)
            );
            Vec::new()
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
            // `false` says that no window has the focus. Without an answer, that
            // is open until `propose`.
            let none = matches!(selection, Some(Value::Boolean(false)));
            let selection = selection
                .filter(|_| !none)
                .map(decision::id)
                .transpose()?
                .map(WindowId);
            if selection.is_some_and(|id| view.live.window(id).is_none()) {
                return Err(Error::runtime("unknown selected window"));
            }
            if changed || selection.is_some() {
                // Never redirect a queued close to an unconfirmed selection.
                p.selected = selection;
                p.undecided = selection.is_none() && !none;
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
            decision::decode(result, view.live, p.can, out, &mut p.stack)?;
            p.selected = out.focus;
            p.undecided = false;
            Ok(())
        })
    }

    // Raw reads only. No plugin code runs while saving.
    fn save(&self, out: &mut Vec<u8>) -> bool {
        let Some(state) = &self.state else {
            return false;
        };
        let schema = self.definition.schema();
        put_bytes(out, schema.id().as_bytes());
        put(out, schema.version().into());
        let scalar = |value, out: &mut Vec<u8>| {
            match value {
                Value::Boolean(b) => put(out, b.into()),
                Value::Integer(n) => {
                    put(out, 2);
                    put_signed(out, n);
                }
                Value::String(s) if s.as_bytes().len() <= 256 => {
                    put(out, 3);
                    put_bytes(out, &s.as_bytes());
                }
                _ => return false,
            }
            true
        };
        state.pairs::<Value, Value>().all(|pair| {
            pair.is_ok_and(|(k, v)| scalar(k, out) && scalar(v, out)) && out.len() <= LIMIT
        })
    }

    fn restore(
        &mut self,
        saved: &[u8],
        live: &Live,
        settings: &Settings,
    ) -> std::result::Result<(), &'static str> {
        self.run("restore", |p| {
            let mut from = Reader::new(saved);
            let schema = p.definition.schema();
            if from.bytes() != Some(schema.id().as_bytes())
                || from.number() != Some(schema.version().into())
            {
                return Err(Error::runtime("saved state is from another plugin"));
            }
            let state = p
                .state
                .as_ref()
                .ok_or_else(|| Error::runtime("missing policy state"))?;
            state.clear()?;
            let damaged = || Error::runtime("damaged saved policy state");
            let scalar = |from: &mut Reader| {
                let value = match from.number()? {
                    b @ 0..=1 => Value::Boolean(b == 1),
                    2 => Value::Integer(from.signed()?),
                    3 => return Some(p.lua.create_string(from.bytes()?).map(Value::String)),
                    _ => return None,
                };
                Some(Ok(value))
            };
            while !from.finished() {
                let key = scalar(&mut from).ok_or_else(damaged)??;
                let value = scalar(&mut from).ok_or_else(damaged)??;
                state.raw_set(key, value)?;
            }
            Ok(())
        })?;
        self.initialize(live, &Past::default(), settings)
    }
}
