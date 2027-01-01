//! Decode descriptor and configuration tables without coercion or metamethods.
use super::{array, keys, text};
use crate::config::{fault::unknown_option, rules};
use mlua::{Error, Result, Table, Value};
use wadi_engine::{
    Abilities,
    descriptor::{Definition, Field, Kind, MAX_PRESETS, Options, Value as Setting},
};

pub(super) fn definition(t: Table) -> Result<Definition<usize>> {
    keys(&t, &["id", "version", "actions", "fields", "can"])?;
    let id = text(t.raw_get("id")?)?;
    if matches!(id.as_str(), "scrolling" | "floating_rust") {
        return Err(Error::runtime("duplicate built-in policy ID"));
    }
    let version = t
        .raw_get::<Value>("version")?
        .as_integer()
        .and_then(|v| u16::try_from(v).ok())
        .ok_or_else(|| Error::runtime("expected integer version"))?;
    let mut actions = Vec::new();
    if let Some(names) = t.raw_get::<Option<Table>>("actions")? {
        for i in array(&names, 128)? {
            actions.push((text(names.raw_get(i)?)?, actions.len()));
        }
    }
    let fields = match t.raw_get::<Option<Table>>("fields")? {
        Some(list) => fields(list, 0, &mut 128)?,
        None => Vec::new(),
    };
    let mut can = Abilities::default();
    if let Some(names) = t.raw_get::<Option<Table>>("can")? {
        for i in array(&names, 2)? {
            match text(names.raw_get(i)?)?.as_str() {
                "maximize" => can.maximize = true,
                "minimize" => can.minimize = true,
                other => {
                    return Err(Error::runtime(format!(
                        "can expected \"maximize\" or \"minimize\", not {other:?}"
                    )));
                }
            }
        }
    }
    let definition = Definition::new(id, version, fields, actions).map_err(Error::runtime)?;
    Ok(definition.with_abilities(can))
}

fn fields(list: Table, depth: usize, remaining: &mut usize) -> Result<Vec<Field>> {
    if depth >= 8 {
        return Err(Error::runtime("policy fields nested too deeply"));
    }
    let mut result = Vec::new();
    let indices = array(&list, *remaining)?;
    *remaining -= list.raw_len();
    for i in indices {
        let f: Table = list.raw_get(i)?;
        let name = text(f.raw_get("name")?)?;
        let description = text(f.raw_get("description")?)?;
        let tag = text(f.raw_get("kind")?)?;
        let extra = match tag.as_str() {
            "integer" => &["min", "max"][..],
            "choice" => &["choices"],
            "group" => &["fields"],
            _ => &[],
        };
        let mut allowed = vec!["name", "description", "kind"];
        if tag != "group" {
            allowed.push("default");
        }
        allowed.extend_from_slice(extra);
        keys(&f, &allowed)?;
        let bound = |key| {
            f.raw_get::<Value>(key)?
                .as_integer()
                .ok_or_else(|| Error::runtime(format!("{name}.{key} expected integer")))
        };
        let kind = match tag.as_str() {
            "integer" => Kind::Integer {
                min: bound("min")?,
                max: bound("max")?,
            },
            "boolean" => Kind::Boolean,
            "size" => Kind::Size,
            "ratios" => Kind::Ratios,
            "choice" => {
                let choices: Table = f.raw_get("choices")?;
                Kind::Choice(
                    array(&choices, 64)?
                        .map(|i| text(choices.raw_get(i)?))
                        .collect::<Result<_>>()?,
                )
            }
            "group" => Kind::Group(fields(f.raw_get("fields")?, depth + 1, remaining)?),
            _ => return Err(Error::runtime(format!("{name} unknown field kind {tag}"))),
        };
        let default = if matches!(kind, Kind::Group(_)) {
            Setting::Group(Vec::new())
        } else {
            setting(&name, &kind, f.raw_get("default")?)?
        };
        result.push(Field {
            name,
            description,
            kind,
            default,
        });
    }
    Ok(result)
}

fn setting(name: &str, kind: &Kind, value: Value) -> Result<Setting> {
    Ok(match (kind, value) {
        (Kind::Integer { .. }, Value::Integer(n)) => Setting::Integer(n),
        (Kind::Boolean, Value::Boolean(b)) => Setting::Boolean(b),
        (Kind::Choice(_), v) => Setting::Choice(text(v)?),
        (Kind::Group(fields), Value::Table(t)) => Setting::Group(options(name, fields, t)?),
        (Kind::Size, Value::Table(t)) => {
            keys(&t, &["pixels"])?;
            Setting::Size(rules::size("size_px", t.raw_get("pixels")?)?)
        }
        (Kind::Size, v) => Setting::Size(rules::size("size", v)?),
        (Kind::Ratios, Value::Table(t)) => Setting::Ratios(
            array(&t, MAX_PRESETS)?
                .map(|i| rules::ratio(name, t.raw_get(i)?))
                .collect::<Result<_>>()?,
        ),
        _ => return Err(Error::runtime(format!("{name} invalid setting"))),
    })
}

pub(in crate::config) fn options(id: &str, fields: &[Field], t: Table) -> Result<Options> {
    let mut entries = Vec::new();
    let mut pairs = t.pairs::<Value, Value>().collect::<Result<Vec<_>>>()?;
    pairs.sort_by(|a, b| match (&a.0, &b.0) {
        (Value::String(a), Value::String(b)) => a.as_bytes().cmp(&b.as_bytes()),
        _ => std::cmp::Ordering::Equal,
    });
    for (key, value) in pairs {
        let name = text(key)?;
        let field = fields.iter().find(|f| f.name == name).ok_or_else(|| {
            let known = fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>();
            unknown_option(id, &name, &known)
        })?;
        if matches!(field.kind, Kind::Integer { .. }) && !matches!(value, Value::Integer(_)) {
            return Err(Error::runtime(format!("{id}.{name} expected integer")));
        }
        let value = setting(&name, &field.kind, value)?;
        entries.push((name, value));
    }
    Ok(entries)
}
