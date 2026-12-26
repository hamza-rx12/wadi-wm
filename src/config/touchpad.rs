//! Touchpad settings, applied by Wadi's own compositor when it owns the seat.
use mlua::Value;

/// None keeps what libinput chose for the device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "nested", derive(serde::Serialize, serde::Deserialize))]
pub struct Touchpad {
    pub natural_scroll: Option<bool>,
    pub tap: Option<bool>,
    /// Click with two or three fingers instead of in a corner.
    pub clickfinger: Option<bool>,
    pub disable_while_typing: Option<bool>,
    /// Pointer speed in thousandths, -1000 to 1000.
    pub speed: Option<i32>,
    /// Scrolling distance in thousandths.
    pub scroll_speed: Option<i32>,
}

impl Touchpad {
    pub const NAMES: &[&str] = &[
        "natural_scroll",
        "tap",
        "clickfinger",
        "disable_while_typing",
        "speed",
        "scroll_speed",
    ];

    pub fn set(&mut self, field: &str, value: &Value) -> Result<(), String> {
        let flag = || match value {
            Value::Boolean(on) => Ok(Some(*on)),
            _ => Err(format!("touchpad.{field} must be true or false")),
        };
        let number = |low: f64, high: f64| {
            let n = match value {
                Value::Integer(n) => *n as f64,
                Value::Number(n) => *n,
                _ => f64::NAN,
            };
            if (low..=high).contains(&n) {
                Ok(Some((n * 1000.).round() as i32))
            } else {
                Err(format!("touchpad.{field} must be a number {low}..{high}"))
            }
        };
        match field {
            "natural_scroll" => self.natural_scroll = flag()?,
            "tap" => self.tap = flag()?,
            "clickfinger" => self.clickfinger = flag()?,
            "disable_while_typing" => self.disable_while_typing = flag()?,
            "speed" => self.speed = number(-1., 1.)?,
            "scroll_speed" => self.scroll_speed = number(0.1, 10.)?,
            _ => return Err(format!("touchpad has no option {field:?}")),
        }
        Ok(())
    }
}
