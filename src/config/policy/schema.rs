//! Decode descriptor and configuration tables without coercion or metamethods.
use super::{array, keys, text};
use crate::{
    config::{
        fault::{Problem, unknown_option},
        rules,
    },
    managers,
};
use mlua::{Error, Result, Table, Value};
use wadi_engine::{
    Abilities, Size,
    descriptor::{Definition, Field, Kind, MAX_PRESETS, Options, Value as Setting},
};

pub(super) fn definition(t: Table) -> Result<Definition<usize>> {
    keys(&t, &["id", "version", "actions", "fields", "can"])?;
    let id = text(t.raw_get("id")?)?;
    if managers::built_in(&id) {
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

// An older name of a size, for pixels only.
pub(in crate::config) const SIZE: &str = "default_column_width";
pub(in crate::config) const SIZE_PIXELS: &str = "column_width_px";

/// What a configuration can set, for a message about a name that is not there.
pub(in crate::config) fn names(fields: &[Field]) -> Vec<&str> {
    let names = fields.iter().map(|f| f.name.as_str());
    let size = |f: &Field| f.name == SIZE && f.kind == Kind::Size;
    let older = fields.iter().any(size) && !fields.iter().any(|f| f.name == SIZE_PIXELS);
    names.chain(older.then_some(SIZE_PIXELS)).collect()
}

fn setting(name: &str, kind: &Kind, value: Value) -> Result<Setting> {
    Ok(match (kind, value) {
        (Kind::Integer { .. }, Value::Integer(n)) => Setting::Integer(n),
        (Kind::Integer { .. }, _) => {
            return Err(Error::runtime(format!("{name} expected integer")));
        }
        (Kind::Boolean, Value::Boolean(b)) => Setting::Boolean(b),
        (Kind::Boolean, _) => {
            return Err(Error::runtime(format!("{name} must be true or false")));
        }
        (Kind::Choice(_), v) => Setting::Choice(text(v)?),
        (Kind::Group(fields), Value::Table(t)) => Setting::Group(options(name, fields, t)?),
        (Kind::Size, v) => Setting::Size(size(name, v)?),
        (Kind::Ratios, value) => {
            let list = value.as_table().and_then(|t| {
                let places = array(t, MAX_PRESETS).ok()?;
                (!places.is_empty()).then_some((t, places))
            });
            let Some((t, places)) = list else {
                return Err(Error::runtime(format!(
                    "{name} expects an array of 1 to {MAX_PRESETS} ratios"
                )));
            };
            Setting::Ratios(
                places
                    .map(|i| rules::ratio(&format!("{name}[{i}]"), t.raw_get(i)?))
                    .collect::<Result<_>>()?,
            )
        }
        (Kind::Group(_), _) => return Err(Error::runtime(format!("{name} invalid setting"))),
    })
}

/// A part of the display, or `{ pixels = 600 }`.
pub(in crate::config) fn size(name: &str, value: Value) -> Result<Size> {
    let Value::Table(t) = value else {
        return rules::ratio(name, value).map(Size::Ratio);
    };
    keys(&t, &["pixels"])?;
    rules::pixels(name, t.raw_get("pixels")?)
}

pub(in crate::config) fn options(id: &str, fields: &[Field], t: Table) -> Result<Options> {
    let mut entries = Vec::new();
    let mut pairs = t.pairs::<Value, Value>().collect::<Result<Vec<_>>>()?;
    pairs.sort_by(|a, b| match (&a.0, &b.0) {
        (Value::String(a), Value::String(b)) => a.as_bytes().cmp(&b.as_bytes()),
        _ => std::cmp::Ordering::Equal,
    });
    for (key, value) in pairs {
        let name = match key {
            Value::Integer(place) => place.to_string(),
            key => text(key)?,
        };
        let path = format!("{id}.{name}");
        let known = names(fields);
        if name == "border" && !known.contains(&"border") {
            return Err(Problem::new(format!("{id} has no option {name:?}"))
                .option(&name)
                .hint(Some("use wadi.layout for the border".into()))
                .into());
        }
        if !known.contains(&name.as_str()) {
            return Err(unknown_option(id, &name, &known));
        }
        entries.push(match fields.iter().find(|f| f.name == name) {
            Some(field) => (name, setting(&path, &field.kind, value)?),
            None => (SIZE.into(), Setting::Size(rules::pixels(&path, value)?)),
        });
    }
    Ok(entries)
}
