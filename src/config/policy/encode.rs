//! Independent snapshots. A policy can retain or mutate a table without
//! changing the next view or pinning a reference to host state.
use super::Settings;
use mlua::{Error, Lua, Result, Table};
use wadi::{
    desktop::DragKind,
    layout::{Direction, Rect, Size, Slot},
    wm::{
        Change, Event, Live, Output, Past, Target, View, Window,
        descriptor::{Options, Value},
    },
};

macro_rules! record {
    ($lua:expr, $($key:literal => $value:expr),+ $(,)?) => {{
        let t = $lua.create_table_with_capacity(0, [$($key),+].len())?;
        $(t.raw_set($key, $value)?;)+
        t
    }};
}

// Lua IDs are decimal strings even beyond its signed integer range.
// Format directly into the maximum u64 width and let Lua intern the bytes.
fn decimal(lua: &Lua, value: u64) -> Result<mlua::LuaString> {
    use std::io::{Cursor, Write};
    let mut buffer = Cursor::new([0u8; 20]);
    write!(buffer, "{value}").map_err(Error::external)?;
    lua.create_string(&buffer.get_ref()[..buffer.position() as usize])
}

fn rect(lua: &Lua, r: Rect) -> Result<Table> {
    Ok(record!(lua, "x" => r.x, "y" => r.y, "width" => r.width, "height" => r.height))
}

fn slot(lua: &Lua, s: Slot) -> Result<Table> {
    let r = s
        .outer_rect()
        .ok_or_else(|| Error::runtime("unrepresentable slot"))?;
    let t = record!(lua,
        "id" => decimal(lua, s.id.0)?,
        "x" => r.x,
        "y" => r.y,
        "width" => r.width,
        "height" => r.height,
        "border" => s.border,
        "floating" => s.floating,
    );
    if s.maximized {
        t.raw_set("maximized", true)?;
    }
    Ok(t)
}

fn output(lua: &Lua, o: Output) -> Result<Table> {
    Ok(record!(lua,
        "id" => decimal(lua, o.id.0)?,
        "area" => rect(lua, o.area)?,
        "usable" => o.usable.map(|r| rect(lua, r)).transpose()?,
    ))
}

fn window(lua: &Lua, w: Window) -> Result<Table> {
    let h = w.hints;
    let hints = record!(lua,
        "min_width" => h.min_width,
        "min_height" => h.min_height,
        "max_width" => h.max_width,
        "max_height" => h.max_height,
        "width" => h.width,
        "height" => h.height,
    );
    Ok(record!(lua,
        "id" => decimal(lua, w.id.0)?,
        "parent" => w.parent.map(|p| decimal(lua, p.0)).transpose()?,
        "hints" => hints,
        "focusable" => w.focusable,
    ))
}

fn list<T: Copy, V: mlua::IntoLua>(
    lua: &Lua,
    items: &[T],
    encode: impl Fn(&Lua, T) -> Result<V>,
) -> Result<Table> {
    let t = lua.create_table_with_capacity(items.len(), 0)?;
    for (i, &item) in items.iter().enumerate() {
        t.raw_set(i + 1, encode(lua, item)?)?;
    }
    Ok(t)
}

pub(super) fn live(lua: &Lua, l: &Live) -> Result<Table> {
    Ok(record!(lua,
        "windows" => list(lua, l.windows(), window)?,
        "outputs" => list(lua, l.outputs(), output)?,
    ))
}

pub(super) fn past(lua: &Lua, p: &Past) -> Result<Table> {
    let shown = lua.create_table()?;
    for &(output, number) in p.shown() {
        shown.raw_set(decimal(lua, output.0)?, number)?;
    }
    let homes = lua.create_table_with_capacity(0, p.homes().len())?;
    for h in p.homes() {
        let home = record!(lua, "output" => decimal(lua, h.output.0)?, "number" => h.number);
        homes.raw_set(decimal(lua, h.window.0)?, home)?;
    }
    Ok(record!(lua,
        "active" => p.active().map(|o| decimal(lua, o.0)).transpose()?,
        "shown" => shown,
        "homes" => homes,
    ))
}

fn options(lua: &Lua, entries: &Options) -> Result<Table> {
    let t = lua.create_table_with_capacity(0, entries.len())?;
    for (name, value) in entries {
        match value {
            Value::Integer(n) => t.raw_set(name.as_str(), *n)?,
            Value::Boolean(b) => t.raw_set(name.as_str(), *b)?,
            Value::Choice(s) => t.raw_set(name.as_str(), s.as_str())?,
            Value::Size(Size::Pixels(n)) => {
                t.raw_set(name.as_str(), record!(lua, "pixels" => *n))?
            }
            Value::Size(Size::Ratio(n)) => t.raw_set(name.as_str(), f64::from(*n) / 1000.)?,
            Value::Ratios(v) => t.raw_set(
                name.as_str(),
                lua.create_sequence_from(v.iter().map(|n| f64::from(*n) / 1000.))?,
            )?,
            Value::Group(v) => t.raw_set(name.as_str(), options(lua, v)?)?,
        }
    }
    Ok(t)
}

pub(super) fn settings(lua: &Lua, s: &Settings) -> Result<Table> {
    let t = options(lua, &s.options)?;
    t.raw_set("border", s.border)?;
    Ok(t)
}

pub(super) fn view(lua: &Lua, v: &View<'_, Settings>) -> Result<Table> {
    let p = v.previous;
    let targets = list(lua, p.targets(), |lua, target| {
        Ok(match target {
            Target::Hidden(id) => record!(lua, "id" => decimal(lua, id.0)?, "hidden" => true),
            Target::Minimized(id) => record!(lua,
                "id" => decimal(lua, id.0)?,
                "hidden" => true,
                "minimized" => true,
            ),
            Target::Placed(o, s) => {
                let t = slot(lua, s)?;
                t.raw_set("output", decimal(lua, o.0)?)?;
                t
            }
        })
    })?;
    let previous = record!(lua,
        "targets" => targets,
        "stack" => list(lua, p.stack(), |lua, w| decimal(lua, w.0))?,
        "active" => p.active().map(|o| decimal(lua, o.0)).transpose()?,
        "focus" => p.focus().map(|w| decimal(lua, w.0)).transpose()?,
    );
    Ok(record!(lua,
        "live" => live(lua, v.live)?,
        "dirty" => v.dirty,
        "settings" => settings(lua, v.settings)?,
        "previous" => previous,
        "old_window" => v.old_window.map(|w| window(lua, w)).transpose()?,
    ))
}

pub(super) fn event(lua: &Lua, e: Event<usize>, actions: &[String]) -> Result<Table> {
    let t = lua.create_table_with_capacity(0, 4)?;
    let kind = match e {
        Event::OpenWith(w, ()) | Event::Change(Change::Open(w)) => {
            t.raw_set("window", window(lua, w)?)?;
            "open"
        }
        Event::Change(Change::Update(w)) => {
            t.raw_set("window", window(lua, w)?)?;
            "update"
        }
        Event::Change(Change::Close(id)) => {
            t.raw_set("id", decimal(lua, id.0)?)?;
            "close"
        }
        Event::Change(Change::Connect(o)) => {
            t.raw_set("output", output(lua, o)?)?;
            "connect"
        }
        Event::Change(Change::Output(o)) => {
            t.raw_set("output", output(lua, o)?)?;
            "output"
        }
        Event::Change(Change::Disconnect(id)) => {
            t.raw_set("id", decimal(lua, id.0)?)?;
            "disconnect"
        }
        Event::Focus(id) => {
            t.raw_set("id", decimal(lua, id.0)?)?;
            "focus"
        }
        Event::Reveal(id) => {
            t.raw_set("id", decimal(lua, id.0)?)?;
            t.raw_set("reveal", true)?;
            "focus"
        }
        Event::Maximize(id, on) => {
            t.raw_set("id", decimal(lua, id.0)?)?;
            t.raw_set("on", on)?;
            "maximize"
        }
        Event::Minimize(id) => {
            t.raw_set("id", decimal(lua, id.0)?)?;
            "minimize"
        }
        Event::Workspace(output, number) => {
            t.raw_set("output", decimal(lua, output.0)?)?;
            t.raw_set("number", number)?;
            "workspace"
        }
        Event::Navigate(d) => {
            t.raw_set(
                "direction",
                match d {
                    Direction::Left => "left",
                    Direction::Right => "right",
                    Direction::Up => "up",
                    Direction::Down => "down",
                },
            )?;
            "navigate"
        }
        Event::Command(index) => {
            t.raw_set(
                "name",
                actions
                    .get(index)
                    .ok_or_else(|| Error::runtime("unknown policy command"))?
                    .as_str(),
            )?;
            "command"
        }
        Event::BeginDrag {
            sample,
            moving,
            kind,
            grip,
        } => {
            let s = slot(lua, sample)?;
            s.raw_set("area", rect(lua, sample.work_area())?)?;
            t.raw_set("sample", s)?;
            t.raw_set("moving", moving)?;
            t.raw_set("grip", record!(lua, "x" => grip.0, "y" => grip.1))?;
            if let DragKind::Resize(e) = kind {
                t.raw_set(
                    "edges",
                    record!(lua,
                        "left" => e.left,
                        "right" => e.right,
                        "top" => e.top,
                        "bottom" => e.bottom,
                    ),
                )?;
            }
            "begin_drag"
        }
        Event::Drag { id, delta } => {
            t.raw_set("id", decimal(lua, id.0)?)?;
            t.raw_set("dx", delta.0)?;
            t.raw_set("dy", delta.1)?;
            "drag"
        }
        Event::EndDrag(id) => {
            t.raw_set("id", decimal(lua, id.0)?)?;
            "end_drag"
        }
    };
    t.raw_set("kind", kind)?;
    Ok(t)
}
