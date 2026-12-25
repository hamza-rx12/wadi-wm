//! Keyboard layout and typing repeat, applied by Wadi's own compositor.
//! Checked at load, because libxkbcommon ignores unknown models and options.
use mlua::Value;
use std::{fs, path::Path};
use xkbcommon::xkb;

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "nested", derive(serde::Serialize, serde::Deserialize))]
pub struct Keyboard {
    /// Comma-separated XKB names. Empty selects XKB_DEFAULT_* or the default.
    pub layout: String,
    pub variant: String,
    pub model: String,
    /// None selects XKB_DEFAULT_OPTIONS. An empty string selects no options.
    pub options: Option<String>,
    /// Repeats per second in applications. Zero disables repeat.
    pub typing_rate: i32,
    pub typing_delay: i32,
}

impl Default for Keyboard {
    fn default() -> Self {
        Self {
            layout: String::new(),
            variant: String::new(),
            model: String::new(),
            options: None,
            typing_rate: 25,
            typing_delay: 400,
        }
    }
}

impl Keyboard {
    /// Return false for a field that belongs to someone else.
    pub fn set(&mut self, field: &str, value: &Value) -> Result<bool, String> {
        let text = || {
            let Value::String(s) = value else {
                return Err(format!("keyboard.{field} must be a string"));
            };
            let s = s
                .to_str()
                .map_err(|_| format!("keyboard.{field} must be UTF-8"))?;
            // These names select files. Allow only what XKB rules use.
            if s.len() > 256
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-+,:.()".contains(&b))
            {
                return Err(format!(
                    "keyboard.{field} has an invalid XKB name {:?}",
                    &*s
                ));
            }
            Ok(s.to_owned())
        };
        let number = |low, high| match value {
            Value::Integer(n) if (low..=high).contains(n) => Ok(*n as i32),
            _ => Err(format!("keyboard.{field} must be an integer {low}..{high}")),
        };
        match field {
            "layout" => self.layout = text()?,
            "variant" => self.variant = text()?,
            "model" => self.model = text()?,
            "options" => self.options = Some(text()?),
            "typing_rate" => self.typing_rate = number(0, 100)?,
            "typing_delay" => self.typing_delay = number(100, 5000)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub fn same_keymap(&self, other: &Self) -> bool {
        (&self.layout, &self.variant, &self.model, &self.options)
            == (&other.layout, &other.variant, &other.model, &other.options)
    }

    /// Compile the keymap and look up every name before anything is replaced.
    pub fn validate(&self) -> Result<(), String> {
        if self.same_keymap(&Self::default()) {
            return Ok(());
        }
        let layouts = self.layout.split(',').count();
        if !self.variant.is_empty()
            && (self.layout.is_empty() || self.variant.split(',').count() > layouts)
        {
            return Err("keyboard.variant needs one keyboard.layout per variant".into());
        }
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let rules = std::env::var("XKB_DEFAULT_RULES")
            .ok()
            .filter(|r| !r.is_empty() && !r.contains('/'))
            .unwrap_or("evdev".into());
        let mut sources = Vec::new();
        for path in context.include_paths() {
            for name in [rules.clone(), format!("{rules}.lst")] {
                sources.extend(fs::read_to_string(Path::new(path).join("rules").join(name)));
            }
        }
        for (field, section, names) in [
            ("model", "model", Some(self.model.as_str())),
            ("options", "option", self.options.as_deref()),
        ] {
            for name in names.unwrap_or_default().split(',') {
                if !name.is_empty()
                    && !sources.is_empty()
                    && !sources.iter().any(|text| lists(text, section, name))
                {
                    return Err(format!("keyboard.{field} has an unknown name {name:?}"));
                }
            }
        }
        let keymap = xkb::Keymap::new_from_names(
            &context,
            "",
            &self.model,
            &self.layout,
            &self.variant,
            self.options.clone(),
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .ok_or_else(|| {
            format!(
                "keyboard layout {:?} with variant {:?} does not exist or does not compile",
                self.layout, self.variant
            )
        })?;
        // XKB drops groups beyond its limit of four.
        if !self.layout.is_empty() && keymap.num_layouts() as usize != layouts {
            return Err(format!(
                "keyboard.layout {:?} has empty or too many layouts",
                self.layout
            ));
        }
        Ok(())
    }
}

// Both files group lines under "! section" headers. Rules match on the names
// left of "=". Lists put one name first, followed by its description.
fn lists(text: &str, section: &str, name: &str) -> bool {
    let mut inside = false;
    for line in text.lines() {
        if let Some(header) = line.trim_start().strip_prefix('!') {
            inside = header
                .split('=')
                .next()
                .is_some_and(|h| h.split_whitespace().any(|word| word == section));
        } else if inside {
            let found = match line.split_once('=') {
                Some((names, _)) => names.split_whitespace().any(|n| n == name),
                None => line.split_whitespace().next() == Some(name),
            };
            if found {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_come_only_from_their_own_section() {
        let rules = "! model = keycodes\n pc105 = evdev\n! option\t= symbols\n  compose:ralt = +compose(ralt)\n";
        assert!(lists(rules, "option", "compose:ralt"));
        assert!(!lists(rules, "option", "compose(ralt)"));
        assert!(!lists(rules, "option", "pc105"));
        let list = "! model\n  pc105  Generic 105-key PC\n! option\n  caps:swapescape Swap\n";
        assert!(lists(list, "model", "pc105"));
        assert!(!lists(list, "model", "Generic"));
        assert!(lists(list, "option", "caps:swapescape"));
    }
}
