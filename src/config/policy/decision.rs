use super::{array, keys, text};
use mlua::{Error, Result, Table, Value};
use wadi::{
    desktop::OutputId,
    layout::{Rect, Slot, WindowId},
    wm::{Abilities, Home, Live, Proposal, Target, Workspace},
};

pub(super) fn id(value: Value) -> Result<u64> {
    if let Value::String(s) = value
        && s.as_bytes().len() <= 20
    {
        let s = s.to_str()?;
        if !s.is_empty()
            && (s.len() == 1 || !s.starts_with('0'))
            && s.bytes().all(|c| c.is_ascii_digit())
            && let Ok(n) = s.parse()
        {
            return Ok(n);
        }
    }
    Err(Error::runtime("expected canonical decimal u64 ID"))
}

fn flag(t: &Table, key: &str) -> Result<bool> {
    match t.raw_get(key)? {
        Value::Nil => Ok(false),
        Value::Boolean(b) => Ok(b),
        _ => Err(Error::runtime(format!("{key} expected boolean"))),
    }
}

/// Whoever uses a state has to say so. Otherwise no button would offer it.
fn state(t: &Table, key: &str, able: bool, ability: &str) -> Result<bool> {
    let on = flag(t, key)?;
    if on && !able {
        return Err(Error::runtime(format!(
            "{key} needs can = {{ {ability:?} }} in the descriptor"
        )));
    }
    Ok(on)
}

fn target(t: Table, live: &Live, can: Abilities) -> Result<Target> {
    let window = WindowId(id(t.raw_get("id")?)?);
    if flag(&t, "hidden")? {
        keys(&t, &["id", "hidden", "minimized"])?;
        let minimized = state(&t, "minimized", can.minimize, "minimize")?;
        return Ok(if minimized {
            Target::Minimized(window)
        } else {
            Target::Hidden(window)
        });
    }
    keys(
        &t,
        &[
            "id",
            "output",
            "x",
            "y",
            "width",
            "height",
            "border",
            "floating",
            "maximized",
        ],
    )?;
    let output = OutputId(id(t.raw_get("output")?)?);
    let area = live
        .output(output)
        .and_then(|o| o.usable)
        .ok_or_else(|| Error::runtime("missing usable output"))?;
    let number = |key| {
        t.raw_get::<Value>(key)?
            .as_integer()
            .and_then(|n| i32::try_from(n).ok())
            .ok_or_else(|| Error::runtime(format!("{key} expected i32")))
    };
    let outer = Rect {
        x: number("x")?,
        y: number("y")?,
        width: number("width")?,
        height: number("height")?,
    };
    let mut slot = Slot::new(
        window,
        area,
        outer,
        number("border")?,
        flag(&t, "floating")?,
    )
    .ok_or_else(|| Error::runtime("invalid target geometry"))?;
    slot.maximized = state(&t, "maximized", can.maximize, "maximize")?;
    Ok(Target::Placed(output, slot))
}

fn number(t: &Table) -> Result<u32> {
    let number = t.raw_get::<Value>("number")?.as_integer();
    number
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0)
        .ok_or_else(|| Error::runtime("number expected an integer from 1 to 4294967295"))
}

/// The engine leaves out what is not live.
pub(super) fn homes(t: Table) -> Result<Vec<Home>> {
    let mut homes = Vec::new();
    for pair in t.pairs::<Value, Table>() {
        let (window, home) = pair?;
        keys(&home, &["output", "number"])?;
        homes.push(Home {
            window: WindowId(id(window)?),
            output: OutputId(id(home.raw_get("output")?)?),
            number: number(&home)?,
        });
    }
    Ok(homes)
}

fn workspace(t: Table) -> Result<Workspace> {
    keys(&t, &["output", "number", "name", "shown"])?;
    let number = number(&t)?;
    let name = match t.raw_get("name")? {
        Value::Nil => String::new(),
        name => text(name)?,
    };
    if name.len() > Workspace::NAME || name.chars().any(char::is_control) {
        return Err(Error::runtime(format!(
            "name expected up to {} bytes without control characters",
            Workspace::NAME
        )));
    }
    Ok(Workspace {
        output: OutputId(id(t.raw_get("output")?)?),
        number,
        name,
        shown: flag(&t, "shown")?,
    })
}

pub(super) fn decode(
    t: Table,
    live: &Live,
    can: Abilities,
    out: &mut Proposal,
    stack: &mut Vec<WindowId>,
) -> Result<()> {
    keys(
        &t,
        &[
            "targets",
            "stack",
            "focus",
            "active",
            "hide_rest",
            "raise_focus",
            "workspaces",
        ],
    )?;
    let limit = live.windows().len();
    out.active = t
        .raw_get::<Option<Value>>("active")?
        .map(id)
        .transpose()?
        .map(OutputId);
    out.focus = t
        .raw_get::<Option<Value>>("focus")?
        .map(id)
        .transpose()?
        .map(WindowId);
    out.hide_rest = flag(&t, "hide_rest")?;
    out.raise_focus = flag(&t, "raise_focus")?;
    if let Some(targets) = t.raw_get::<Option<Table>>("targets")? {
        for i in array(&targets, limit)? {
            out.target(target(targets.raw_get(i)?, live, can)?);
        }
    }
    if let Some(order) = t.raw_get::<Option<Table>>("stack")? {
        stack.clear();
        for i in array(&order, limit)? {
            stack.push(WindowId(id(order.raw_get(i)?)?));
        }
        out.restack(stack);
    }
    if let Some(list) = t.raw_get::<Option<Table>>("workspaces")? {
        for i in array(&list, Workspace::LIMIT)? {
            out.workspace(workspace(list.raw_get(i)?)?);
        }
    }
    Ok(())
}
