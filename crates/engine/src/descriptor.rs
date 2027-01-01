//! Metadata and typed bindings for window managers.
//! No running one is required to inspect the catalog.
//!
//! ```
//! use wadi_engine::descriptor::*;
//!
//! #[derive(Clone, Copy, Debug, PartialEq)]
//! enum Command { ShowNext }
//!
//! let margin = Field {
//!     name: "margin".into(),
//!     description: "Space around the window in logical pixels".into(),
//!     kind: Kind::Integer { min: 0, max: 100 },
//!     default: Value::Integer(8),
//! };
//! let actions = vec![("show_next".into(), Command::ShowNext)];
//! let tiny = Definition::new("one_at_a_time", 1, vec![margin], actions)?;
//!
//! let schema = lookup(&[tiny.schema()], "one_at_a_time")?;
//! assert_eq!(schema.validate(&[])?, [("margin".into(), Value::Integer(8))]);
//! assert!(schema.validate(&[("margin".into(), Value::Integer(-1))]).is_err());
//! let action = tiny.resolve("show_next", Source::Explicit)?;
//! assert_eq!(action, Some(Binding::Command(Command::ShowNext)));
//! # Ok::<(), String>(())
//! ```
use crate::{Abilities, Direction, Size};

pub const MAX_PIXELS: i32 = 65535;
pub const MAX_PRESETS: usize = 64;

pub fn ratio(value: f64) -> Result<u16, &'static str> {
    if !(0.001..=1.0).contains(&value) {
        return Err("expected a ratio in 0.001..=1");
    }
    Ok((value * 1000.0).round() as u16)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Integer(i64),
    Boolean(bool),
    Choice(String),
    Size(Size),
    /// Strictly increasing thousandths.
    Ratios(Vec<u16>),
    Group(Options),
}

pub type Options = Vec<(String, Value)>;

#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    Integer { min: i64, max: i64 },
    Boolean,
    Choice(Vec<String>),
    Size,
    Ratios,
    Group(Vec<Field>),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub description: String,
    pub kind: Kind,
    pub default: Value,
}

fn identifier(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn definitions(path: &str, fields: &[Field]) -> Result<(), String> {
    for (i, f) in fields.iter().enumerate() {
        let key = format!("{path}.{}", f.name);
        if !identifier(&f.name) || f.description.trim().is_empty() {
            return Err(format!(
                "{key} requires a lowercase identifier and description"
            ));
        }
        if fields[..i].iter().any(|other| other.name == f.name) {
            return Err(format!("{key} duplicate field"));
        }
        match &f.kind {
            Kind::Integer { min, max } if min > max => {
                return Err(format!("{key} inverted bounds"));
            }
            Kind::Choice(names)
                if names.is_empty()
                    || names
                        .iter()
                        .enumerate()
                        .any(|(j, n)| n.trim().is_empty() || names[..j].contains(n)) =>
            {
                return Err(format!("{key} choices must be nonempty and unique"));
            }
            Kind::Group(children) => {
                if children.is_empty() || !matches!(&f.default, Value::Group(v) if v.is_empty()) {
                    return Err(format!(
                        "{key} use child defaults and an empty group default"
                    ));
                }
                definitions(&key, children)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn validate(path: &str, fields: &[Field], input: &[(String, Value)]) -> Result<Options, String> {
    for (i, (name, _)) in input.iter().enumerate() {
        if !fields.iter().any(|f| &f.name == name) {
            let allowed: Vec<_> = fields.iter().map(|f| f.name.as_str()).collect();
            return Err(format!(
                "{path}.{name} unknown field, expected one of {allowed:?}"
            ));
        }
        if input[..i].iter().any(|(n, _)| n == name) {
            return Err(format!("{path}.{name} duplicate value"));
        }
    }
    let mut result = Vec::with_capacity(fields.len());
    for f in fields {
        let key = format!("{path}.{}", f.name);
        let value = input
            .iter()
            .find(|(n, _)| n == &f.name)
            .map_or(&f.default, |(_, v)| v);
        let checked = match (&f.kind, value) {
            (Kind::Group(children), Value::Group(entries)) => {
                Value::Group(validate(&key, children, entries)?)
            }
            (Kind::Boolean, Value::Boolean(_)) => value.clone(),
            (Kind::Integer { min, max }, Value::Integer(n)) if (min..=max).contains(&n) => {
                value.clone()
            }
            (Kind::Choice(names), Value::Choice(n)) if names.contains(n) => value.clone(),
            (Kind::Size, Value::Size(Size::Ratio(1..=1000) | Size::Pixels(1..=MAX_PIXELS))) => {
                value.clone()
            }
            (Kind::Ratios, Value::Ratios(v))
                if (1..=MAX_PRESETS).contains(&v.len())
                    && v.iter().all(|n| (1..=1000).contains(n))
                    && v.is_sorted_by(|a, b| a < b) =>
            {
                value.clone()
            }
            (Kind::Ratios, _) => {
                return Err(format!(
                    "{key} expected 1..={MAX_PRESETS} strictly increasing ratios in thousandths (1..=1000)"
                ));
            }
            (Kind::Size, _) => {
                return Err(format!(
                    "{key} expected 1..={MAX_PIXELS} pixels or 1..=1000 thousandths"
                ));
            }
            (Kind::Group(_), _) => return Err(format!("{key} expected a group")),
            (kind, _) => return Err(format!("{key} expected {kind:?}")),
        };
        result.push((f.name.clone(), checked));
    }
    Ok(result)
}

#[derive(Debug, PartialEq, Eq)]
pub struct Descriptor {
    id: String,
    version: u16,
    fields: Vec<Field>,
    actions: Vec<String>,
    abilities: Abilities,
}

impl Descriptor {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn version(&self) -> u16 {
        self.version
    }
    pub fn fields(&self) -> &[Field] {
        &self.fields
    }
    pub fn actions(&self) -> &[String] {
        &self.actions
    }
    pub fn abilities(&self) -> Abilities {
        self.abilities
    }
    pub fn validate(&self, input: &[(String, Value)]) -> Result<Options, String> {
        validate(&self.id, &self.fields, input)
    }
}

/// Check the whole local list, including entries after the requested ID.
pub fn lookup<'a>(catalog: &[&'a Descriptor], id: &str) -> Result<&'a Descriptor, String> {
    for (i, item) in catalog.iter().enumerate() {
        if catalog[..i].iter().any(|other| other.id == item.id) {
            return Err(format!("duplicate policy ID {}", item.id));
        }
    }
    catalog.iter().copied().find(|d| d.id == id).ok_or_else(|| {
        format!(
            "unknown policy {id:?}, available {:?}",
            catalog.iter().map(|d| d.id()).collect::<Vec<_>>()
        )
    })
}

pub const COMMON: [(&str, Direction); 4] = [
    ("focus_left", Direction::Left),
    ("focus_right", Direction::Right),
    ("focus_up", Direction::Up),
    ("focus_down", Direction::Down),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Binding<C> {
    Navigate(Direction),
    Command(C),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Inherited,
    Explicit,
}

#[derive(Debug)]
pub struct Definition<C> {
    schema: Descriptor,
    commands: Vec<C>,
}

impl<C: Copy> Definition<C> {
    pub fn new(
        id: impl Into<String>,
        version: u16,
        fields: Vec<Field>,
        actions: Vec<(String, C)>,
    ) -> Result<Self, String> {
        let id = id.into();
        if !identifier(&id) || version != 1 {
            return Err(format!(
                "{id:?} expected a lowercase policy ID and schema version 1, got {version}"
            ));
        }
        if let Some(reserved) = fields
            .iter()
            .find(|f| matches!(f.name.as_str(), "id" | "version" | "border" | "actions"))
        {
            return Err(format!(
                "{id}.{} reserved field, keep identity and appearance separate",
                reserved.name
            ));
        }
        definitions(&id, &fields)?;
        let (actions, commands): (Vec<_>, Vec<_>) = actions.into_iter().unzip();
        for (i, name) in actions.iter().enumerate() {
            if !identifier(name)
                || actions[..i].contains(name)
                || fields.iter().any(|f| &f.name == name)
                || COMMON.iter().any(|(n, _)| *n == name)
                || matches!(
                    name.as_str(),
                    "stop"
                        | "reload"
                        | "spawn"
                        | "close_window"
                        | "focus_window"
                        | "toggle_fullscreen"
                        | "recover"
                )
            {
                return Err(format!("{id}.{name} invalid, duplicate or reserved action"));
            }
        }
        let schema = Descriptor {
            id,
            version,
            fields,
            actions,
            abilities: Abilities::default(),
        };
        schema
            .validate(&[])
            .map_err(|e| format!("invalid default for {e}"))?;
        Ok(Self { schema, commands })
    }

    /// Without this, the WM can neither maximize nor minimize.
    pub fn with_abilities(mut self, can: Abilities) -> Self {
        self.schema.abilities = can;
        self
    }

    pub fn schema(&self) -> &Descriptor {
        &self.schema
    }
    pub fn actions(&self) -> impl Iterator<Item = (&str, C)> {
        self.schema
            .actions
            .iter()
            .map(String::as_str)
            .zip(self.commands.iter().copied())
    }

    pub fn resolve(&self, name: &str, source: Source) -> Result<Option<Binding<C>>, String> {
        if let Some((_, dir)) = COMMON.iter().find(|(n, _)| *n == name) {
            return Ok(Some(Binding::Navigate(*dir)));
        }
        if let Some((_, command)) = self.actions().find(|(n, _)| *n == name) {
            return Ok(Some(Binding::Command(command)));
        }
        match source {
            Source::Inherited => Ok(None),
            Source::Explicit => Err(format!(
                "{} unsupported action {name:?}, available {:?}",
                self.schema.id, self.schema.actions
            )),
        }
    }
}
