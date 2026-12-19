//! Build a complete replacement before touching any live bindings.
mod script;

use crate::input::{self, Action, Key};
use script::Script;
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};
use wadi::layout::Options;

pub struct Config {
    pub layout: Options,
    pub animation: wadi::layout::motion::Animation,
    pub keys: BTreeMap<Key, Action>,
    pub mouse: Mouse,
    script: Option<Script>,
}

pub struct Mouse {
    pub move_window: Option<Key>,
    pub resize: Option<Key>,
}

impl Default for Mouse {
    fn default() -> Self {
        let button = |symbol| {
            Some(Key {
                symbol,
                logo: true,
                ..Key::default()
            })
        };
        Self {
            move_window: button(0x110),
            resize: button(0x111),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            layout: Options::default(),
            animation: Default::default(),
            keys: input::defaults(),
            mouse: Mouse::default(),
            script: None,
        }
    }
}

fn user_path(xdg: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    xdg.filter(|p| p.is_absolute())
        .or_else(|| home.filter(|p| p.is_absolute()).map(|p| p.join(".config")))
        .map(|p| p.join("wadi/init.lua"))
}

pub fn path() -> Option<PathBuf> {
    user_path(
        env::var_os("XDG_CONFIG_HOME").map(Into::into),
        env::var_os("HOME").map(Into::into),
    )
}

impl Config {
    pub fn load() -> Result<Self, String> {
        let Some(path) = path() else {
            return Ok(Self::default());
        };
        match Self::read(&path) {
            Ok(Some(config)) => Ok(config),
            Ok(None) => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn read(path: &Path) -> Result<Option<Self>, Box<dyn std::error::Error>> {
        let file = match fs::OpenOptions::new()
            .read(true)
            .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
            .open(path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if !file.metadata()?.is_file() {
            return Err("expected a regular file".into());
        }
        const MAX: u64 = 1024 * 1024;
        let mut source = String::new();
        file.take(MAX + 1).read_to_string(&mut source)?;
        if source.len() as u64 > MAX {
            return Err("configuration exceeds 1 MiB".into());
        }
        Ok(Some(Script::parse(path, &source)?))
    }

    pub fn callback(&self, index: usize) -> mlua::Result<Vec<Action>> {
        self.script
            .as_ref()
            .ok_or_else(|| mlua::Error::runtime("no active script"))?
            .call(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wadi::layout::{Direction, Size};

    fn parse(script: &str) -> mlua::Result<Config> {
        Script::parse(
            Path::new("test/init.lua"),
            &format!("local w=require('wadi')\n{script}"),
        )
    }

    #[test]
    fn xdg_must_be_absolute() {
        let home = Some(PathBuf::from("/home/test"));
        for xdg in [None, Some("".into()), Some("relative".into())] {
            assert_eq!(
                user_path(xdg, home.clone()),
                Some("/home/test/.config/wadi/init.lua".into())
            );
        }
        assert_eq!(
            user_path(Some("/etc/example".into()), home),
            Some("/etc/example/wadi/init.lua".into())
        );
        assert_eq!(user_path(None, None), None);
    }

    #[test]
    fn bindings_override_defaults_and_resolve_without_a_vm() {
        let cfg = parse(
            "w.layout{gaps=12,default_column_width=0.333,center_focused_column=true}
        w.bind('Alt+Shift+H',w.focus_left)
        w.bind('Super+H',w.focus_right)
        w.unbind('Super+Q')",
        )
        .unwrap();
        assert_eq!(cfg.layout.width, Size::Ratio(333));
        assert_eq!(cfg.layout.gap, 12);
        assert!(cfg.layout.center);
        assert_eq!(
            cfg.keys[&Key::parse("shift+alt+h").unwrap()],
            Action::Navigate(Direction::Left)
        );
        assert_eq!(
            cfg.keys[&Key::parse("super+h").unwrap()],
            Action::Navigate(Direction::Right)
        );
        assert!(!cfg.keys.contains_key(&Key::parse("super+q").unwrap()));
        assert!(cfg.script.is_none());
    }

    #[test]
    fn callback_errors_discard_partial_commands_and_leave_vm_usable() {
        let cfg = parse(
            "w.bind('Super+A',function() w.close_window() error('bad') end)
        w.bind('Super+B',function() while true do end end)
        w.bind('Super+C',function() w.focus_left() w.spawn('foot','-T','two words') end)",
        )
        .unwrap();
        assert!(cfg.callback(0).unwrap_err().to_string().contains("bad"));
        assert!(cfg.callback(1).unwrap_err().to_string().contains("budget"));
        assert_eq!(
            cfg.callback(2).unwrap(),
            [
                Action::Navigate(Direction::Left),
                Action::Spawn(vec!["foot".into(), "-T".into(), "two words".into()])
            ]
        );
    }

    #[test]
    fn reject_malformed_config_without_panics() {
        for source in [
            "w.animation{duration=-1}",
            "w.animation{easing='bad'}",
            "w.mouse{move='Super+Right'}",
            "w.layout{gap=1}",
            "w.layout{gaps=-1}",
            "w.layout{gaps='1'}",
            "w.layout{center_focused_column=1}",
            "w.layout{column_width_px=0}",
            "w.layout{default_column_width=0/0}",
            "w.layout{column_width_px=10,default_column_width=0.5}",
            "w.bind('Super+Super+A',w.close_window)",
            "w.bind('Super+unknownkey',w.stop)",
            r"w.bind('Super+A\0B',w.stop)",
            "w.spawn('foot')",
            "while true do end",
            "local invalid = ",
            "error('failure')",
        ] {
            assert!(parse(source).is_err(), "{source}");
        }
    }
}
