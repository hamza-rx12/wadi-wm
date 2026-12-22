use super::{array, keys};
use mlua::{Error, Result, Table, Value};
use wadi::{
    desktop::OutputId,
    layout::{Rect, Slot, WindowId},
    wm::{Live, Proposal, Target},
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

fn target(t: Table, live: &Live) -> Result<Target> {
    let window = WindowId(id(t.raw_get("id")?)?);
    if flag(&t, "hidden")? {
        keys(&t, &["id", "hidden"])?;
        return Ok(Target::Hidden(window));
    }
    keys(
        &t,
        &[
            "id", "output", "x", "y", "width", "height", "border", "floating",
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
    let slot = Slot::new(
        window,
        area,
        outer,
        number("border")?,
        flag(&t, "floating")?,
    )
    .ok_or_else(|| Error::runtime("invalid target geometry"))?;
    Ok(Target::Placed(output, slot))
}

pub(super) fn decode(
    t: Table,
    live: &Live,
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
            out.target(target(targets.raw_get(i)?, live)?);
        }
    }
    if let Some(order) = t.raw_get::<Option<Table>>("stack")? {
        stack.clear();
        for i in array(&order, limit)? {
            stack.push(WindowId(id(order.raw_get(i)?)?));
        }
        out.restack(stack);
    }
    Ok(())
}
