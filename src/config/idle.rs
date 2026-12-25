//! When Wadi's own compositor locks and switches displays off by itself.
use mlua::Value;

/// Times are seconds without input. None turns a timer off.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "nested", derive(serde::Serialize, serde::Deserialize))]
pub struct Idle {
    pub lock: Option<u32>,
    pub displays_off: Option<u32>,
    /// Replaces `displays_off` on a locked screen when it comes sooner. It
    /// also counts from the moment of the lock.
    pub displays_off_locked: Option<u32>,
    /// The program that draws the password screen.
    pub lock_program: Vec<String>,
    /// Hold sleep back until the screen is locked.
    pub before_sleep: bool,
    /// Follow the lid of a laptop.
    pub lid: bool,
    /// Programs to start after a time, in the order of the configuration.
    pub programs: Vec<(u32, Vec<String>)>,
}

impl Default for Idle {
    fn default() -> Self {
        Self {
            lock: Some(300),
            displays_off: Some(330),
            displays_off_locked: Some(30),
            lock_program: vec!["swaylock".into(), "-f".into()],
            before_sleep: true,
            lid: true,
            programs: Vec::new(),
        }
    }
}

impl Idle {
    pub fn set(&mut self, field: &str, value: &Value) -> Result<(), String> {
        let slot = match field {
            "lock" => &mut self.lock,
            "displays_off" => &mut self.displays_off,
            "displays_off_locked" => &mut self.displays_off_locked,
            _ => {
                return Err(format!(
                    "unknown idle.{field} (expected lock, displays_off or displays_off_locked)"
                ));
            }
        };
        *slot = match value {
            Value::Boolean(false) => None,
            value => Some(
                seconds(value)
                    .ok_or_else(|| format!("idle.{field} must be 1..=86400 seconds or false"))?,
            ),
        };
        Ok(())
    }
}

pub fn seconds(value: &Value) -> Option<u32> {
    match value {
        Value::Integer(n) => u32::try_from(*n).ok(),
        // Lua writes 5 * 60 as an integer but 0.5 * 60 as a float.
        Value::Number(n) if n.fract() == 0. && (1. ..=86400.).contains(n) => Some(*n as u32),
        _ => None,
    }
    .filter(|n| (1..=86400).contains(n))
}
