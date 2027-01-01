//! Compile exact-match rules once. Opening a window never calls Lua to decide placement.
use super::{Config, fault::check_option, script::fields};
use mlua::{Error, Result, Table, Value};
use wadi::desktop::Placement;
use wadi_engine::{Size, WindowId, descriptor::MAX_PIXELS};

#[derive(Default, Debug, Clone)]
pub struct WindowInfo {
    pub app_id: Option<String>,
    pub title: Option<String>,
    pub parent: Option<WindowId>,
}

#[derive(Default)]
pub(super) struct Rule {
    app_id: Option<String>,
    title: Option<String>,
    has_parent: Option<bool>,
    placement: Placement,
}

const OPTIONS: &[&str] = &[
    "app_id",
    "title",
    "has_parent",
    "floating",
    "workspace",
    "width",
    "width_px",
    "height",
    "height_px",
];

impl Rule {
    pub(super) fn parse(table: Table) -> Result<Self> {
        let mut rule = Self::default();
        for (key, value) in fields(table)? {
            check_option("rule", &key, OPTIONS)?;
            let p = &mut rule.placement;
            match (key.as_str(), value) {
                ("app_id", Value::String(s)) => rule.app_id = Some(s.to_str()?.to_owned()),
                ("title", Value::String(s)) => rule.title = Some(s.to_str()?.to_owned()),
                ("has_parent", Value::Boolean(b)) => rule.has_parent = Some(b),
                ("floating", Value::Boolean(b)) => p.floating = Some(b),
                ("workspace", value) => p.workspace = Some(number(&key, value)?),
                ("width" | "width_px", value) if p.width.is_none() => {
                    p.width = Some(size(&key, value)?)
                }
                ("height" | "height_px", value) if p.height.is_none() => {
                    p.height = Some(size(&key, value)?)
                }
                ("width" | "width_px" | "height" | "height_px", _) => {
                    return Err(Error::runtime("use either ratio or pixel size per axis"));
                }
                _ => {
                    return Err(Error::runtime(format!(
                        "rule.{key} is not the kind of value it needs"
                    )));
                }
            }
        }
        if rule.app_id.is_none() && rule.title.is_none() && rule.has_parent.is_none() {
            return Err(Error::runtime("rule needs app_id, title or has_parent"));
        }
        if rule.placement == Placement::default() {
            return Err(Error::runtime("rule needs at least one placement setting"));
        }
        Ok(rule)
    }

    fn matches(&self, window: &WindowInfo) -> bool {
        self.app_id
            .as_ref()
            .is_none_or(|s| Some(s) == window.app_id.as_ref())
            && self
                .title
                .as_ref()
                .is_none_or(|s| Some(s) == window.title.as_ref())
            && self.has_parent.is_none_or(|b| b == window.parent.is_some())
    }
}

impl Config {
    /// Later matches override only the preferences they explicitly set.
    pub fn placement(&self, window: &WindowInfo) -> Placement {
        let mut result = Placement::default();
        for rule in self.rules.iter().filter(|r| r.matches(window)) {
            let p = rule.placement;
            result.workspace = p.workspace.or(result.workspace);
            result.floating = p.floating.or(result.floating);
            result.width = p.width.or(result.width);
            result.height = p.height.or(result.height);
        }
        result
    }
}

pub(super) fn number(field: &str, value: Value) -> Result<u32> {
    match value {
        Value::Integer(n) if (1..=i64::from(u32::MAX)).contains(&n) => Ok(n as u32),
        _ => Err(Error::runtime(format!(
            "{field} must be an integer in 1..=4294967295"
        ))),
    }
}

pub(super) fn size(field: &str, value: Value) -> Result<Size> {
    if field.ends_with("_px") {
        return pixels(field, value);
    }
    ratio(field, value).map(Size::Ratio)
}

pub(super) fn pixels(field: &str, value: Value) -> Result<Size> {
    match value {
        Value::Integer(n) if (1..=i64::from(MAX_PIXELS)).contains(&n) => Ok(Size::Pixels(n as i32)),
        _ => Err(Error::runtime(format!(
            "{field} must be an integer in 1..={MAX_PIXELS}"
        ))),
    }
}

pub(super) fn ratio(field: &str, value: Value) -> Result<u16> {
    let ratio = match value {
        Value::Integer(n) => n as f64,
        Value::Number(n) => n,
        _ => 0.0,
    };
    wadi_engine::descriptor::ratio(ratio).map_err(|e| Error::runtime(format!("{field} {e}")))
}
