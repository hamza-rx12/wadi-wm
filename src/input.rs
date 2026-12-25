//! Actions and key descriptions shared by defaults, scripts and the adapter.
use wadi::{
    desktop::{Command, OutputAction},
    layout::{Direction, WindowId},
};
use xkbcommon::xkb::{self, keysyms::*};

pub use wadi::desktop::Axis;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Action {
    Focus(WindowId),
    Navigate(Direction),
    Scroll(Command),
    Lua(usize),
    Float(crate::floating_rust::Command),
    Fullscreen,
    Close,
    Stop,
    Spawn(Vec<String>),
    Reload,
    /// Load again with another setup.
    Setup(String),
    /// Wadi's own compositor does these two without its window manager.
    Lock,
    DisplaysOff,
    Callback(usize),
}

/// How a binding behaves beyond one press on an unlocked screen.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Press {
    pub repeating: bool,
    pub locked: bool,
}

impl Press {
    /// A lock must never let Lua or a window action run. Programs named in
    /// the binding itself need neither.
    pub fn check(self, action: Option<&Action>) -> Result<(), &'static str> {
        let program = matches!(action, Some(Action::Spawn(_)));
        if self.locked && !program && action != Some(&Action::DisplaysOff) {
            return Err("only a program given as a list or displays_off can be locked = true");
        }
        if self.repeating && !program && !action.is_some_and(Action::repeatable) {
            return Err(
                "only a program given as a list or a direct focus, move or resize action can be repeating = true",
            );
        }
        Ok(())
    }
}

impl Action {
    /// Repeating a live shortcut must never invoke arbitrary Lua or launch,
    /// close or toggle something while the user holds a key.
    pub fn repeatable(&self) -> bool {
        matches!(
            self,
            Self::Navigate(_) | Self::Scroll(Command::Shift(_) | Command::Resize(..))
        )
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
pub struct Key {
    pub symbol: u32,
    pub logo: bool,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl Key {
    pub const RECOVERY: Self = Self {
        symbol: KEY_Escape,
        logo: true,
        ctrl: true,
        shift: true,
        alt: false,
    };

    /// Above every XKB keysym, so a swipe shares the bindings of keys without
    /// ever matching one.
    const SWIPE: u32 = 0x2000_0000;

    pub fn swipe(fingers: u32, direction: Direction) -> Self {
        let direction = match direction {
            Direction::Left => 0,
            Direction::Right => 1,
            Direction::Up => 2,
            Direction::Down => 3,
        };
        Self {
            symbol: Self::SWIPE | fingers.min(255) << 8 | direction,
            ..Self::default()
        }
    }

    pub fn is_swipe(self) -> bool {
        self.symbol & Self::SWIPE != 0
    }

    pub fn parse(spec: &str) -> Result<Self, String> {
        let mut key = Self::default();
        let mut parts = spec.rsplit('+').map(str::trim);
        let name = parts.next().unwrap_or_default();
        // libxkbcommon's wrapper requires a valid C string.
        if name.is_empty() || name.contains('\0') {
            return Err(format!("invalid key in {spec:?}"));
        }
        key.symbol = xkb::keysym_from_name(name, xkb::KEYSYM_CASE_INSENSITIVE).raw();
        if key.symbol == 0 {
            return Err(format!("unknown XKB key {name:?}"));
        }
        for part in parts {
            let flag = match part.to_ascii_lowercase().as_str() {
                "super" => &mut key.logo,
                "shift" => &mut key.shift,
                "ctrl" => &mut key.ctrl,
                "alt" => &mut key.alt,
                _ => return Err(format!("unknown modifier {part:?} in {spec:?}")),
            };
            if *flag {
                return Err(format!("duplicate modifier {part:?} in {spec:?}"));
            }
            *flag = true;
        }
        Ok(key)
    }
}

pub fn defaults() -> std::collections::BTreeMap<Key, Action> {
    use Direction::*;
    let logo = |symbol| Key {
        symbol,
        logo: true,
        ..Key::default()
    };
    let shifted = |symbol| Key {
        shift: true,
        ..logo(symbol)
    };
    let mut keys = std::collections::BTreeMap::from([
        (logo(KEY_Return), Action::Spawn(vec!["foot".into()])),
        (
            logo(KEY_o),
            Action::Scroll(Command::NextOutput(OutputAction::Focus)),
        ),
        (
            shifted(KEY_o),
            Action::Scroll(Command::NextOutput(OutputAction::MoveWindow)),
        ),
        (
            Key {
                ctrl: true,
                ..logo(KEY_o)
            },
            Action::Scroll(Command::NextOutput(OutputAction::MoveWorkspace)),
        ),
        (
            logo(KEY_Page_Up),
            Action::Scroll(Command::CycleWorkspace { forward: false }),
        ),
        (
            logo(KEY_Page_Down),
            Action::Scroll(Command::CycleWorkspace { forward: true }),
        ),
        (
            logo(KEY_minus),
            Action::Scroll(Command::Resize(Axis::Horizontal, -64)),
        ),
        (
            logo(KEY_equal),
            Action::Scroll(Command::Resize(Axis::Horizontal, 64)),
        ),
        (
            shifted(KEY_minus),
            Action::Scroll(Command::Resize(Axis::Vertical, -64)),
        ),
        (
            shifted(KEY_equal),
            Action::Scroll(Command::Resize(Axis::Vertical, 64)),
        ),
        (logo(KEY_0), Action::Scroll(Command::ResetSize)),
        (logo(KEY_space), Action::Scroll(Command::SwitchLayer)),
        (shifted(KEY_space), Action::Scroll(Command::ToggleFloating)),
        (logo(KEY_f), Action::Fullscreen),
        (logo(KEY_q), Action::Close),
        (shifted(KEY_Escape), Action::Stop),
        (shifted(KEY_r), Action::Reload),
        (logo(KEY_comma), Action::Scroll(Command::Stack)),
        (logo(KEY_period), Action::Scroll(Command::Split)),
    ]);
    for number in 1..=9 {
        let symbol = KEY_1 + number - 1;
        keys.insert(
            logo(symbol),
            Action::Scroll(Command::Workspace {
                number,
                carry: false,
            }),
        );
        keys.insert(
            shifted(symbol),
            Action::Scroll(Command::Workspace {
                number,
                carry: true,
            }),
        );
    }
    for (symbol, dir) in [(KEY_h, Left), (KEY_l, Right), (KEY_k, Up), (KEY_j, Down)] {
        keys.insert(logo(symbol), Action::Navigate(dir));
        keys.insert(shifted(symbol), Action::Scroll(Command::Shift(dir)));
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_direct_focus_move_and_resize_shortcuts_can_repeat() {
        let bindings = defaults();
        for name in [
            "Super+H",
            "Super+Shift+J",
            "Super+Minus",
            "Super+Shift+Equal",
        ] {
            assert!(bindings[&Key::parse(name).unwrap()].repeatable(), "{name}");
        }
        for name in [
            "Super+Return",
            "Super+Q",
            "Super+Shift+Escape",
            "Super+Shift+R",
            "Super+F",
            "Super+Space",
            "Super+O",
            "Super+1",
            "Super+Comma",
            "Super+0",
        ] {
            assert!(!bindings[&Key::parse(name).unwrap()].repeatable(), "{name}");
        }
        assert!(!Action::Callback(0).repeatable());
    }
}
