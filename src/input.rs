//! Actions and key descriptions shared by defaults, scripts and the adapter.
use crate::managers;
use std::{collections::BTreeMap, rc::Rc};
use wadi_engine::{Direction, WindowId, descriptor::Argument};
use xkbcommon::xkb::{self, keysyms::*};

/// An action of one window manager. Without the ID, a shortcut could run
/// whatever another one has in the same place.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WmAction {
    pub wm: Rc<str>,
    /// In the list of its definition, which also says whether it repeats.
    pub place: usize,
    pub argument: Option<Argument>,
    pub repeats: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Action {
    Focus(WindowId),
    Navigate(Direction),
    Wm(WmAction),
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
        match self {
            Self::Navigate(_) => true,
            Self::Wm(action) => action.repeats,
            _ => false,
        }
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

/// The shortcuts of the standard window manager. Another one gets those that
/// belong to none.
pub fn defaults() -> BTreeMap<Key, Action> {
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
    let all = |symbol| Key {
        ctrl: true,
        ..logo(symbol)
    };
    let mut keys = BTreeMap::from([
        (logo(KEY_Return), Action::Spawn(vec!["foot".into()])),
        (logo(KEY_f), Action::Fullscreen),
        (logo(KEY_q), Action::Close),
        (shifted(KEY_Escape), Action::Stop),
        (shifted(KEY_r), Action::Reload),
        (logo(KEY_h), Action::Navigate(Left)),
        (logo(KEY_l), Action::Navigate(Right)),
        (logo(KEY_k), Action::Navigate(Up)),
        (logo(KEY_j), Action::Navigate(Down)),
    ]);
    let named = [
        (logo(KEY_o), "focus_next_output"),
        (shifted(KEY_o), "move_to_next_output"),
        (all(KEY_o), "move_workspace_to_next_output"),
        (logo(KEY_Page_Up), "previous_workspace"),
        (logo(KEY_Page_Down), "next_workspace"),
        (logo(KEY_minus), "narrow"),
        (logo(KEY_equal), "widen"),
        (shifted(KEY_minus), "shrink"),
        (shifted(KEY_equal), "grow"),
        (logo(KEY_0), "reset_size"),
        (logo(KEY_space), "switch_layer"),
        (shifted(KEY_space), "toggle_floating"),
        (logo(KEY_comma), "stack_left"),
        (logo(KEY_period), "split_right"),
        (shifted(KEY_h), "move_left"),
        (shifted(KEY_l), "move_right"),
        (shifted(KEY_k), "move_up"),
        (shifted(KEY_j), "move_down"),
    ];
    let numbered = (1..=9).flat_map(|number| {
        let symbol = KEY_1 + number - 1;
        let argument = Some(Argument::Number(number));
        [
            (logo(symbol), "workspace", argument),
            (shifted(symbol), "move_to_workspace", argument),
        ]
    });
    let standard = managers::standard();
    let actions: BTreeMap<_, _> = managers::actions(standard.schema())
        .map(|(action, command)| (action.name.as_str(), command))
        .collect();
    let named = named.map(|(key, name)| (key, name, None));
    for (key, name, argument) in named.into_iter().chain(numbered) {
        // A test finds every name.
        if let Some(command) = actions.get(name) {
            let command = command.clone();
            keys.insert(
                key,
                Action::Wm(WmAction {
                    argument,
                    ..command
                }),
            );
        }
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_direct_focus_move_and_resize_shortcuts_can_repeat() {
        let bindings = defaults();
        assert_eq!(bindings.len(), 45);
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
        let mut held = Vec::new();
        for id in managers::names() {
            let wm = managers::load(id).unwrap();
            for (action, command) in managers::actions(wm.schema()) {
                if Action::Wm(command).repeatable() {
                    held.push(format!("{id} {}", action.name));
                }
            }
        }
        let expected = [
            "move_left",
            "move_right",
            "move_up",
            "move_down",
            "widen",
            "narrow",
            "grow",
            "shrink",
        ];
        assert_eq!(held, expected.map(|name| format!("scrolling {name}")));
    }
}
