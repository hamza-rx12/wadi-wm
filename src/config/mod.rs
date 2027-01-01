//! Build a complete replacement before touching any live bindings.
mod diagnose;
mod events;
mod fault;
mod idle;
mod keyboard;
pub mod luals;
pub mod policy;
mod rules;
mod script;
pub mod setup;
mod sources;
mod touchpad;
pub use events::Event;
pub use fault::Fault;
pub use idle::Idle;
pub use keyboard::Keyboard;
pub use rules::WindowInfo;
pub use touchpad::Touchpad;

use crate::{
    input::{self, Action, Key},
    managers::{self, Chosen},
};
use script::Script;
pub use setup::{Choice, Setup};
use sources::Sources;
pub use sources::Tried;
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

pub struct Config {
    /// None is the standard window manager as it is without a configuration.
    wm: Option<Box<dyn Chosen>>,
    pub focused_border: [u8; 3],
    pub inactive_border: [u8; 3],
    /// Round window corners in logical pixels, for Wadi's own compositor.
    pub corner_radius: u8,
    /// Thousandths, for Wadi's own compositor. 1000 is opaque.
    pub focused_opacity: u16,
    pub inactive_opacity: u16,
    /// How far shadows reach in logical pixels, for Wadi's own compositor.
    pub shadow_size: u8,
    /// In thousandths.
    pub shadow_opacity: u16,
    /// How far blur spreads colors in logical pixels, for Wadi's own compositor.
    pub blur_size: u8,
    /// Apps draw their own title bars, for Wadi's own compositor.
    pub title_bars: bool,
    /// Whether saving a file reloads, for Wadi's own compositor.
    pub auto_reload: bool,
    /// Whether X11 apps can open, for Wadi's own compositor.
    pub x11: bool,
    pub animation: wadi::layout::motion::Animation,
    pub keys: BTreeMap<Key, Action>,
    /// Only bindings that set an option, for Wadi's own compositor.
    pub presses: BTreeMap<Key, input::Press>,
    pub repeat: KeyRepeat,
    pub keyboard: Keyboard,
    pub touchpad: Touchpad,
    /// Programs that Wadi's own compositor starts once per session.
    pub autostart: Vec<Vec<String>>,
    pub idle: Idle,
    /// Scales in 120ths by output name, for Wadi's own compositor.
    pub outputs: BTreeMap<String, u32>,
    pub mouse: Mouse,
    pub setup: Option<Setup>,
    /// Setups that a shortcut or function can switch to.
    pub reachable: std::collections::BTreeSet<String>,
    /// The files of the load that made this, also those that were missing.
    pub tried: Tried,
    rules: Vec<rules::Rule>,
    script: Option<Script>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyRepeat {
    pub delay: Duration,
    pub interval: Option<Duration>,
}

impl Default for KeyRepeat {
    fn default() -> Self {
        Self {
            delay: Duration::from_millis(400),
            interval: None,
        }
    }
}

#[derive(Clone, Copy)]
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

/// Around each window in logical pixels, without a configuration.
const BORDER: i32 = 2;

impl Config {
    /// The chosen window manager, once. It is not kept here while it runs.
    pub fn take_wm(&mut self) -> Box<dyn Chosen> {
        self.wm.take().unwrap_or_else(|| {
            let standard = managers::standard().choose(&[], BORDER);
            standard.expect("a test starts it with these settings")
        })
    }

    fn program_bytes(&self) -> usize {
        let bound = self.keys.values().filter_map(|action| match action {
            Action::Spawn(argv) => Some(argv),
            _ => None,
        });
        bound
            .chain(&self.autostart)
            .chain([&self.idle.lock_program])
            .chain(self.idle.programs.iter().map(|(_, argv)| argv))
            .flatten()
            .map(|arg| arg.len() + 8)
            .sum()
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            wm: None,
            focused_border: [0x70, 0xca, 0xc0],
            inactive_border: [0x40, 0x46, 0x50],
            corner_radius: 0,
            focused_opacity: 1000,
            inactive_opacity: 1000,
            shadow_size: 0,
            shadow_opacity: 500,
            blur_size: 0,
            title_bars: false,
            x11: true,
            auto_reload: true,
            animation: Default::default(),
            keys: input::defaults(),
            presses: BTreeMap::new(),
            repeat: KeyRepeat::default(),
            keyboard: Keyboard::default(),
            touchpad: Touchpad::default(),
            autostart: Vec::new(),
            idle: Idle::default(),
            outputs: BTreeMap::new(),
            mouse: Mouse::default(),
            setup: None,
            reachable: Default::default(),
            tried: Tried::default(),
            rules: Vec::new(),
            script: None,
        }
    }
}

fn user_path(xdg: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    xdg.filter(|p| p.is_absolute())
        .or_else(|| home.filter(|p| p.is_absolute()).map(|p| p.join(".config")))
        .map(|p| p.join("wadi/init.lua"))
}

/// Folders with plugins and setups that programs have installed, the first
/// one wins. See the XDG Base Directory Specification.
pub fn shared_dirs() -> Vec<PathBuf> {
    let dirs = env::var_os("XDG_DATA_DIRS").filter(|dirs| !dirs.is_empty());
    let dirs = dirs.unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    env::split_paths(&dirs)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("wadi"))
        .collect()
}

pub fn path() -> Option<PathBuf> {
    user_path(
        env::var_os("XDG_CONFIG_HOME").map(Into::into),
        env::var_os("HOME").map(Into::into),
    )
}

/// DIR/KIND/NAME/init.lua in the first folder that has it.
pub fn find<'a>(
    dirs: impl IntoIterator<Item = &'a PathBuf>,
    kind: &str,
    name: &str,
) -> Option<PathBuf> {
    dirs.into_iter()
        .map(|dir| dir.join(kind).join(name).join("init.lua"))
        .find(|path| path.is_file())
}

// The main script and every module use the same open file for validation
// and reading. Opening a FIFO without NONBLOCK could hang a live reload.
fn read_source(path: &Path) -> io::Result<Option<String>> {
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("expected a regular file"));
    }
    const MAX: u64 = 1024 * 1024;
    let mut source = String::new();
    file.take(MAX + 1).read_to_string(&mut source)?;
    if source.len() as u64 > MAX {
        return Err(io::Error::other("configuration exceeds 1 MiB"));
    }
    Ok(Some(source))
}

impl Config {
    /// An explicit path is required to exist. Only the user config home
    /// treats a missing file as a request for built-in defaults.
    pub fn load(file: Option<&Path>) -> Result<Self, Fault> {
        Self::load_setup(file, None)
    }

    /// Load again after this one. It keeps a switched setup, or switches now.
    pub fn next(&self, file: Option<&Path>, switch: Option<String>) -> Result<Self, Fault> {
        let choice = match switch {
            Some(name) => Some(Choice {
                while_named: None,
                name,
            }),
            None => self.setup.as_ref().map(Choice::from),
        };
        Self::load_setup(file, choice.as_ref())
    }

    /// Ends a message about a load, such as ", setup gaming".
    pub fn setup_note(&self) -> String {
        self.setup
            .as_ref()
            .map_or_else(String::new, |s| format!(", setup {}", s.running))
    }

    pub fn load_setup(file: Option<&Path>, choice: Option<&Choice>) -> Result<Self, Fault> {
        let default;
        let path = if let Some(file) = file {
            file
        } else if let Some(user_config) = path() {
            default = user_config;
            &default
        } else {
            return Ok(Self::default());
        };
        let sources = Sources::default();
        let result = Self::read(&sources, path, choice);
        // The tried files are the same whether it worked or not.
        let tried = sources.finish();
        match result {
            Ok(Some(config)) => Ok(Self { tried, ..config }),
            Ok(None) if file.is_some() => Err(Fault {
                tried,
                ..Fault::new(format!("{} not found", path.display()))
            }),
            Ok(None) => Ok(Self {
                tried,
                ..Self::default()
            }),
            Err(fault) => Err(Fault { tried, ..fault }),
        }
    }

    fn read(
        sources: &Sources,
        path: &Path,
        choice: Option<&Choice>,
    ) -> Result<Option<Self>, Fault> {
        let source = match sources.read(path) {
            Ok(Some(source)) => source,
            Ok(None) => return Ok(None),
            Err(e) => {
                return Err(Fault {
                    file: Some(path.to_string_lossy().into_owned()),
                    ..Fault::new(e)
                });
            }
        };
        Script::parse(path, &source, choice, sources)
            .map(Some)
            .map_err(|error| diagnose::fault(&error, sources, path))
    }

    pub fn callback(&self, index: usize) -> Result<Vec<Action>, Fault> {
        let script = self
            .script
            .as_ref()
            .ok_or_else(|| Fault::new("no active script"))?;
        script
            .call(index)
            .map_err(|error| diagnose::run_time(&error, &self.tried))
    }
}

#[cfg(test)]
mod fault_tests;
#[cfg(test)]
mod setup_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        desktop::{Scrolling, Settings},
        managers::tests::{action, unpack},
    };
    use wadi_engine::{Direction, Size, descriptor::Argument};

    pub(super) fn scrolling(config: &mut Config) -> Settings {
        unpack::<Scrolling>(config.take_wm()).1
    }

    fn go(name: &str, number: u32) -> Action {
        action("scrolling", name, Some(Argument::Number(number)))
    }

    fn parse(script: &str) -> mlua::Result<Config> {
        Script::parse(
            Path::new("test/init.lua"),
            &format!("local w=require('wadi')\n{script}"),
            None,
            &Sources::default(),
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
    fn reload_keeps_the_original_owner_of_queued_callbacks() {
        let mut current = parse(
            r#"
            local observed = false
            w.on('focus_changed', function() observed = true end)
            w.bind('Super+A', function()
                if observed then w.focus_up() else w.focus_left() end
            end)
        "#,
        )
        .unwrap();
        let mut new = parse("w.bind('Super+A',function() w.focus_right() end)").unwrap();
        let mut running = current.take_wm().start();
        running.finish().unwrap();
        current.observe(Event::Focus, None);
        let Action::Callback(index) = current.keys[&Key::parse("Super+A").unwrap()] else {
            panic!()
        };
        assert_eq!(
            current.callback(index).unwrap(),
            [Action::Navigate(Direction::Left)]
        );
        assert!(!new.take_wm().replace(&mut running).unwrap());
        let mut retired = std::mem::replace(&mut current, new);
        assert!(retired.pending_observers());
        retired.dispatch_observers(true);
        assert_eq!(
            retired.callback(index).unwrap(),
            [Action::Navigate(Direction::Up)]
        );
        assert_eq!(
            current.callback(index).unwrap(),
            [Action::Navigate(Direction::Right)]
        );
    }

    #[test]
    fn floating_selection_compiles_direct_actions_without_retaining_a_vm() {
        use crate::floating_rust::{Floating, Settings};
        let mut profile = parse(
            r#"
            local factory = require("wadi.wm.floating_rust")
            local a, b = factory.new(), factory.new()
            a.snap_distance = 100
            assert(b.snap_distance == nil)
            b.snap_distance = 4
            w.use(b)
            w.layout {border=3}
            w.bind("Super+Space", w.action("bring_to_front"))
        "#,
        )
        .unwrap();
        assert!(profile.script.is_none());
        let (_, settings) = unpack::<Floating>(profile.take_wm());
        let snap = wadi_engine::descriptor::Value::Integer(4);
        assert_eq!(
            settings,
            Settings::new(&[("snap_distance".into(), snap)], 3).unwrap()
        );
        assert_eq!(
            profile.keys[&Key::parse("Super+Space").unwrap()],
            action("floating_rust", "bring_to_front", None)
        );
        assert!(
            !profile
                .keys
                .contains_key(&Key::parse("Super+Comma").unwrap())
        );
    }

    #[test]
    fn recovery_is_reserved_and_handoff_is_unchanged() {
        for source in [
            "w.unbind('Super+Shift+Ctrl+Escape')",
            "w.bind('Ctrl+Super+Shift+Escape',w.stop)",
        ] {
            assert!(
                parse(source)
                    .err()
                    .unwrap()
                    .to_string()
                    .contains("reserved for native recovery")
            );
        }
        assert_eq!(
            input::defaults()[&Key::parse("Super+Shift+Escape").unwrap()],
            Action::Stop
        );
        assert!(!input::defaults().contains_key(&Key::RECOVERY));
    }

    #[test]
    fn bindings_override_defaults_and_resolve_without_a_vm() {
        let mut cfg = parse(
            "w.layout{gaps=12,default_column_width=0.333,center_focused_column=true}
        w.bind('Alt+Shift+H',w.focus_left)
        w.bind('Super+H',w.focus_right)
        w.unbind('Super+Q')",
        )
        .unwrap();
        let layout = scrolling(&mut cfg).layout;
        assert_eq!(layout.width, Size::Ratio(333));
        assert_eq!(layout.gap, 12);
        assert!(layout.center);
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
    fn only_active_bindings_count_toward_limits_or_keep_lua_alive() {
        let cfg = parse(
            "for n=1,600 do w.bind('Super+A',function() w.workspace(n) end) end
             w.bind('Super+B',function() w.stop() end)
             w.unbind('Super+B')",
        )
        .unwrap();
        assert_eq!(cfg.keys.len(), input::defaults().len() + 1);
        assert_eq!(cfg.callback(0).unwrap(), [go("workspace", 600)]);
        assert!(cfg.callback(1).is_err());

        let cfg = parse(
            "w.bind('Super+B',function() w.stop() end)
             w.unbind('Super+B')
             w.bind('Super+H',function() w.stop() end)
             w.bind('Super+H', w.focus_left)",
        )
        .unwrap();
        assert!(cfg.script.is_none());
        assert_eq!(cfg.keys, input::defaults());

        let cfg = parse(&format!(
            "for n=1,{} do w.bind(string.format('U%04X', 0x400+n),w.focus_left) end
             w.bind('Super+H', function() w.focus_right() end)
             assert(not pcall(w.bind, 'Super+B', w.stop))",
            512 - input::defaults().len()
        ))
        .unwrap();
        assert_eq!(cfg.keys.len(), 512);
        assert_eq!(
            cfg.callback(0).unwrap(),
            [Action::Navigate(Direction::Right)]
        );
    }

    #[test]
    fn protected_calls_preserve_values_and_ordinary_metatables() {
        parse(
            r#"
            local t = setmetatable({}, {__index={x=42}})
            assert(t.x == 42)
            local mt = getmetatable(t)
            mt.__index.x = 41
            assert(t.x == 41)
            mt.__index = {x=42}
            assert(t.x == 41)
            setmetatable(t, mt)
            assert(getmetatable(t) == mt and t.x == 42)
            local other = setmetatable({}, {__metatable='protected'})
            assert(getmetatable(other) == 'protected')
            assert(not pcall(setmetatable, other, nil))
            assert(getmetatable(setmetatable({}, nil)) == nil)
            assert(('word'):upper() == 'WORD')
            local ok, a, b, c = xpcall(function(x) return nil,x,7 end, tostring, t)
            assert(ok and a == nil and b == t and c == 7)
            local failed, err = xpcall(function() error(t) end, function(e) return e.x end)
            assert(not failed and err == 42)
            assert(not pcall(function() error("normal failure") end))
        "#,
        )
        .unwrap();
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
    fn column_presets_are_validated_and_dispatched_without_lua() {
        let mut cfg = parse(
            "w.layout {column_widths={0.3333,0.5,1}}
             w.layout {margin=0}
             w.bind('Super+R', w.next_column_width)
             w.bind('Super+Shift+R', w.previous_column_width)",
        )
        .unwrap();
        assert_eq!(scrolling(&mut cfg).column_widths, [333, 500, 1000]);
        for (key, name) in [
            ("Super+R", "next_column_width"),
            ("Super+Shift+R", "previous_column_width"),
        ] {
            assert_eq!(
                cfg.keys[&Key::parse(key).unwrap()],
                action("scrolling", name, None)
            );
        }
        assert!(cfg.script.is_none());
        for value in [
            "1",
            "{}",
            "{0.5,0.4}",
            "{0.5,0.5001}",
            "{0}",
            "{1.1}",
            "{0/0}",
            "{'0.5'}",
            "{[0]=0.25,0.5}",
            "{0.2,[3]=0.5}",
            "{0.5,foo=0.7}",
            "(function() local t={} for i=1,65 do t[i]=i/100 end return t end)()",
        ] {
            let source = format!("w.layout {{column_widths={value}}}");
            assert!(parse(&source).is_err(), "{source}");
        }
    }

    #[test]
    fn an_action_takes_its_value_from_the_binding() {
        let cfg = parse(
            "w.bind('F1', w.action('workspace', 3))
             w.bind('F2', w.action('column_width', 0.5))
             w.bind('F3', w.action('column_width', {pixels=400}))
             w.bind('F4', w.action('stack_left'))",
        )
        .unwrap();
        let size = |size| action("scrolling", "column_width", Some(Argument::Size(size)));
        for (key, expected) in [
            ("F1", go("workspace", 3)),
            ("F2", size(Size::Ratio(500))),
            ("F3", size(Size::Pixels(400))),
            ("F4", action("scrolling", "stack_left", None)),
        ] {
            assert_eq!(cfg.keys[&Key::parse(key).unwrap()], expected);
        }
        assert!(cfg.script.is_none());
        for (call, says) in [
            (
                "'workspace'",
                "needs a value, as in wadi.action(\"workspace\", VALUE)",
            ),
            ("'workspace', 0", "workspace must be an integer in 1.."),
            ("'column_width', 2", "column_width "),
            ("'column_width', {pixel=2}", "pixel"),
            ("'stack_left', 1", "\"stack_left\" takes no value"),
            ("'focus_left', 1", "\"focus_left\" takes no value"),
        ] {
            let error = parse(&format!("w.action({call})")).err().unwrap();
            assert!(error.to_string().contains(says), "{call}: {error}");
        }
    }

    #[test]
    fn a_wrong_option_is_named() {
        let ratios = "column_widths expects an array of 1 to 64 ratios";
        for (source, says) in [
            ("w.layout{column_widths=0.5}", ratios),
            ("w.layout{column_widths={}}", ratios),
            (
                "local wm = w.plugin('scrolling') wm[1] = 5 w.use(wm)",
                "scrolling has no option \"1\"",
            ),
        ] {
            let error = parse(source).err().unwrap().to_string();
            assert!(error.contains(says), "{source}: {error}");
        }
    }

    #[test]
    fn caught_setting_errors_cannot_partially_change_the_config() {
        let cfg = parse(
            r#"
            w.mouse {move='Alt+Left'}
            assert(not pcall(w.mouse, {move='Super+Right',resize='bad'}))
            local colors = {focused_border='#112233', inactive_border='#334455'}
            local first = next(colors)
            colors[next(colors, first)] = 'bad'
            assert(not pcall(w.appearance, colors))
            "#,
        )
        .unwrap();
        assert_eq!(cfg.mouse.move_window.unwrap().symbol, 0x110);
        assert!(cfg.mouse.move_window.unwrap().alt);
        let defaults = Config::default();
        assert_eq!(cfg.focused_border, defaults.focused_border);
        assert_eq!(cfg.inactive_border, defaults.inactive_border);
    }

    #[test]
    fn output_scales_are_checked_and_stored_in_120ths() {
        let cfg = parse(
            "w.output('eDP-1', {scale=1.6}) w.output('DP-2', {scale=1.33})
             w.output('DP-2', {scale=2})
             assert(not pcall(w.output, 'eDP-1', {scale=9}))",
        )
        .unwrap();
        let expected = [("DP-2".into(), 240), ("eDP-1".into(), 192)];
        assert_eq!(cfg.outputs, expected.into());
        for bad in [
            "'eDP-1', {scale=0.5}",
            "'eDP-1', {scale=4.1}",
            "'eDP-1', {scale=0/0}",
            "'eDP-1', {scale='1.6'}",
            "'eDP-1', {}",
            "'eDP-1', {scale=1, mode='1x1'}",
            "'', {scale=1}",
            "'e DP', {scale=1}",
            "('x'):rep(65), {scale=1}",
        ] {
            let error = parse(&format!("w.output({bad})")).err();
            let error = error.unwrap_or_else(|| panic!("accepted {bad}"));
            assert!(error.to_string().contains("output"), "{bad}: {error}");
        }
    }

    #[test]
    fn keyboard_layouts_are_compiled_before_they_are_accepted() {
        let cfg = parse(
            "w.keyboard {layout='us,fr', variant=',oss', model='pc105',
                options='compose:ralt,grp:alt_shift_toggle', typing_rate=0, typing_delay=250}
             assert(not pcall(w.keyboard,{layout='de',typing_rate=-1}))",
        )
        .unwrap();
        assert_eq!(cfg.keyboard.layout, "us,fr");
        assert_eq!(
            (cfg.keyboard.typing_rate, cfg.keyboard.typing_delay),
            (0, 250)
        );
        assert_eq!(cfg.repeat, KeyRepeat::default());
        for bad in [
            "layout='zz'",
            "layout='us,'",
            "layout='us,fr,de,es,it'",
            "layout='../../etc/passwd'",
            "layout='us\\0'",
            "layout=1",
            "layout='us',variant='nope'",
            "layout='us',variant=',oss'",
            "variant='oss'",
            "model='nope'",
            "options='compose:ralt,foo:bar'",
            "options={}",
            "typing_rate=101",
            "typing_delay=99",
        ] {
            let error = parse(&format!("w.keyboard {{{bad}}}")).err();
            let error = error.unwrap_or_else(|| panic!("{bad} accepted"));
            assert!(error.to_string().contains("keyboard"), "{bad}: {error}");
        }
    }

    #[test]
    fn programs_bind_as_lists_with_checked_options() {
        let key = |name| Key::parse(name).unwrap();
        let cfg = parse(
            "w.bind('XF86AudioMute', {'mute'})
             w.bind('XF86AudioRaiseVolume', {'vol', 'two words'}, {repeating=true, locked=true})
             w.bind('Super+H', w.focus_left, {repeating=true})
             w.bind('Super+L', w.focus_right, {locked=false})
             w.bind('XF86AudioPlay', {'play'}, {locked=true})
             w.bind('XF86AudioPlay', {'play'})",
        )
        .unwrap();
        assert!(cfg.script.is_none(), "no Lua is needed at run time");
        let volume = &cfg.keys[&key("XF86AudioRaiseVolume")];
        assert_eq!(
            *volume,
            Action::Spawn(vec!["vol".into(), "two words".into()])
        );
        let press = |repeating, locked| input::Press { repeating, locked };
        assert_eq!(
            cfg.presses,
            BTreeMap::from([
                (key("XF86AudioRaiseVolume"), press(true, true)),
                (key("Super+H"), press(true, false)),
            ])
        );
        for bad in [
            "w.focus_left, {locked=true}",
            "w.close_window, {locked=true}",
            "w.close_window, {repeating=true}",
            "w.toggle_fullscreen, {repeating=true}",
            "function() end, {locked=true}",
            "function() end, {repeating=true}",
            "{'a'}, {locked=1}",
            "{'a'}, {lock=true}",
            "{'a'}, true",
            "{}",
            "{''}",
            "{'a', 1}",
            "{'a', cwd='/'}",
            "{'a', nil, 'b'}",
            "{'a\\0b'}",
            "'a'",
            "nil",
        ] {
            assert!(parse(&format!("w.bind('F1', {bad})")).is_err(), "{bad}");
        }
        let long = |n| format!("for i=1,{n} do w.bind('F'..i, {{'a', string.rep('b', 4000)}}) end");
        assert!(parse(&long(4)).is_ok());
        assert!(parse(&long(5)).is_err());
    }

    #[test]
    fn swipes_and_touchpad_settings_are_strict() {
        use wadi_engine::Direction;
        let cfg = parse(
            "w.touchpad {natural_scroll=true, speed=-0.5}
             w.touchpad {scroll_speed=2}
             assert(not pcall(w.touchpad, {tap=true, speed=2}))
             w.swipe(3, 'left', w.focus_right, {repeating=true})
             w.swipe(3, 'up', {'a'})
             w.swipe(4, 'up', {'a'})
             w.swipe(4, 'up', false)",
        )
        .unwrap();
        assert_eq!(
            cfg.touchpad,
            Touchpad {
                natural_scroll: Some(true),
                speed: Some(-500),
                scroll_speed: Some(2000),
                ..Default::default()
            }
        );
        let left = Key::swipe(3, Direction::Left);
        assert!(cfg.presses[&left].repeating);
        assert_eq!(
            cfg.keys[&Key::swipe(3, Direction::Up)],
            Action::Spawn(vec!["a".into()])
        );
        assert_eq!(cfg.keys.keys().filter(|key| key.is_swipe()).count(), 2);
        assert!(!input::defaults().iter().any(|(key, _)| key.is_swipe()));
        for bad in [
            "w.touchpad {speed=1.1}",
            "w.touchpad {speed=0/0}",
            "w.touchpad {scroll_speed=0}",
            "w.touchpad {tap=1}",
            "w.touchpad {taps=true}",
            "w.touchpad()",
            "w.swipe(2, 'up', w.focus_left)",
            "w.swipe(6, 'up', w.focus_left)",
            "w.swipe(3.5, 'up', w.focus_left)",
            "w.swipe(3, 'Up', w.focus_left)",
            "w.swipe(3, 'up')",
            "w.swipe(3, 'up', {'a'}, {locked=true})",
            "w.swipe(3, 'up', w.close_window, {repeating=true})",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn idle_settings_are_strict_and_keep_their_defaults() {
        let cfg = parse(
            "w.idle {lock=2*60, displays_off=false}
             w.idle {displays_off_locked=0.5*60}
             assert(not pcall(w.idle, {lock=1, displays_off=0}))
             w.lock_screen {program={'my-lock', '--now'}}
             w.lock_screen {before_sleep=false}
             w.lid(false)
             assert(not pcall(w.lock_screen, {before_sleep=true, program={}}))
             w.on_idle(600, {'saver'}) w.on_idle(20, {'dim', 'it'})
             w.bind('F1', w.lock)
             w.bind('F2', w.displays_off, {locked=true})
             w.bind('F3', function() w.lock() w.displays_off() end)",
        )
        .unwrap();
        assert_eq!(
            cfg.idle,
            Idle {
                lock: Some(120),
                displays_off: None,
                displays_off_locked: Some(30),
                lock_program: vec!["my-lock".into(), "--now".into()],
                before_sleep: false,
                lid: false,
                programs: vec![
                    (600, vec!["saver".into()]),
                    (20, vec!["dim".into(), "it".into()])
                ],
            }
        );
        assert_eq!(cfg.keys[&Key::parse("F1").unwrap()], Action::Lock);
        assert_eq!(cfg.keys[&Key::parse("F2").unwrap()], Action::DisplaysOff);
        let Action::Callback(index) = cfg.keys[&Key::parse("F3").unwrap()] else {
            panic!()
        };
        assert_eq!(
            cfg.callback(index).unwrap(),
            [Action::Lock, Action::DisplaysOff]
        );
        for bad in [
            "w.idle()",
            "w.idle(300, w.lock)",
            "w.idle {lock=true}",
            "w.idle {lock=0}",
            "w.idle {lock=1.5}",
            "w.idle {lock=-5}",
            "w.idle {lock=86401}",
            "w.idle {lock='300'}",
            "w.idle {screen_saver=5}",
            "w.lock_screen {}",
            "w.lock_screen {program='swaylock'}",
            "w.lock_screen {program={}}",
            "w.lock_screen {before_sleep=1}",
            "w.lid(1)",
            "w.lid()",
            "w.lock_screen {program={'a'}, color=1}",
            "w.on_idle({'a'})",
            "w.on_idle(0, {'a'})",
            "w.on_idle(5, w.lock)",
            "w.on_idle(5, {'a'}, 1)",
            "for i=1,33 do w.on_idle(i, {'a'}) end",
            "for i=1,5 do w.on_idle(i, {'a', string.rep('b', 4000)}) end",
            "w.bind('F1', w.lock, {locked=true})",
            "w.bind('F1', w.displays_off, {repeating=true})",
            "w.lock()",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn autostart_keeps_every_program_in_order() {
        let cfg = parse("w.autostart {'a', 'b c'} w.autostart {'a', 'b c'} w.autostart {'d'}");
        assert_eq!(
            cfg.unwrap().autostart,
            [vec!["a", "b c"], vec!["a", "b c"], vec!["d"]]
        );
        for bad in [
            "w.autostart()",
            "w.autostart('a')",
            "w.autostart {}",
            "w.autostart({'a'}, {'b'})",
            "w.autostart {'a', 1}",
            "w.autostart(function() end)",
            "w.bind('F1', function() w.autostart {'a'} end) w.autostart {'', 'a'}",
            "for i=1,5 do w.autostart {'a', string.rep('b', 4000)} end",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn key_repeat_is_opt_in_and_settings_are_atomic() {
        let defaults = Config::default().repeat;
        assert!(defaults.interval.is_none());
        let cfg = parse(
            "w.keyboard {repeat_rate=20}
             w.keyboard {repeat_delay=350}
             assert(not pcall(w.keyboard,{repeat_rate=0,repeat_delay=-1}))",
        )
        .unwrap();
        assert_eq!(cfg.repeat.delay, Duration::from_millis(350));
        assert_eq!(cfg.repeat.interval, Some(Duration::from_millis(50)));
        assert!(cfg.script.is_none());
        let off = parse("w.keyboard {repeat_rate=25} w.keyboard {repeat_rate=0}").unwrap();
        assert_eq!(off.repeat, defaults);
        for setting in [
            "repeat_rate=-1",
            "repeat_rate=61",
            "repeat_rate=2.5",
            "repeat_delay=99",
            "repeat_delay=5001",
            "repeat_delay='300'",
            "unknown=30",
        ] {
            let err = parse(&format!("w.keyboard {{{setting}}}")).err().unwrap();
            assert!(err.to_string().contains("keyboard"), "{setting}: {err}");
        }
    }

    #[test]
    fn callbacks_validate_workspace_numbers_and_argument_types_before_enqueue() {
        let cfg = parse(
            r#"
            local invalid = {'2', 2.0, 1.5, false, 0, -1, 4294967296}
            for _, value in ipairs(invalid) do
                assert(not pcall(w.rule, {app_id='term', workspace=value}))
            end
            w.bind('Super+A', function()
                for _, value in ipairs(invalid) do
                    assert(not pcall(w.workspace, value), tostring(value))
                    assert(not pcall(w.move_to_workspace, value))
                end
                assert(not pcall(w.spawn, 123))
                assert(not pcall(w.spawn, 'foot', 123))
                assert(not pcall(w.spawn, 'foot', string.rep('a', 4097)))
                w.workspace(1)
                w.move_to_workspace(4294967295)
                w.spawn('foot', '', 'two words')
            end)
            "#,
        )
        .unwrap();
        assert_eq!(
            cfg.callback(0).unwrap(),
            [
                go("workspace", 1),
                go("move_to_workspace", u32::MAX),
                Action::Spawn(vec!["foot".into(), String::new(), "two words".into()]),
            ]
        );
    }

    #[test]
    fn placement_uses_exact_metadata_and_combines_only_matching_fields() {
        use wadi::desktop::Placement;
        use wadi_engine::WindowId;
        let cfg = parse(
            "w.rule{app_id='term',workspace=4, floating=true,width=0.42}
             w.rule{app_id='term',title='build',height_px=320,width_px=500}
             w.rule{has_parent=true, floating=false}",
        )
        .unwrap();
        assert!(cfg.script.is_none());
        let mut window = WindowInfo::default();
        assert_eq!(cfg.placement(&window), Placement::default());
        window.app_id = Some("Terminal".into());
        window.title = Some("build".into());
        assert_eq!(cfg.placement(&window), Placement::default());
        window.app_id = Some("term".into());
        assert_eq!(
            cfg.placement(&window),
            Placement {
                workspace: Some(4),
                floating: Some(true),
                width: Some(Size::Pixels(500)),
                height: Some(Size::Pixels(320)),
            }
        );
        window.parent = Some(WindowId(1));
        window.title = None;
        assert_eq!(
            cfg.placement(&window),
            Placement {
                workspace: Some(4),
                floating: Some(false),
                width: Some(Size::Ratio(420)),
                height: None,
            }
        );
    }

    #[test]
    fn observers_keep_snapshots_and_cannot_dispatch_actions() {
        use wadi_engine::WindowId;
        let mut cfg = parse(
            r#"
            local seen
            w.on('window_open', function(window)
                assert(window.parent_id == 3 and window.app_id == 'term')
                seen = window
                w.close_window()
                seen = nil
            end)
            w.on('focus_changed', function(window)
                if not window then seen.lost = true end
            end)
            w.on('window_close', function(window) seen.closed = window.id end)
            w.bind('Super+A', function()
                assert(seen.title == 'first' and seen.lost and not seen.closed)
                w.focus_window(seen.id)
            end)
        "#,
        )
        .unwrap();
        let mut info = WindowInfo {
            title: Some("first".into()),
            app_id: Some("term".into()),
            parent: Some(WindowId(3)),
        };
        cfg.observe(Event::Open, Some((WindowId(9), &info)));
        info.title = Some("second".into());
        cfg.observe(Event::Focus, None);
        assert!(cfg.callback(0).is_err());
        cfg.dispatch_observers(true);
        cfg.observe(Event::Close, Some((WindowId(9), &info)));
        cfg.dispatch_observers(false);
        assert_eq!(cfg.callback(0).unwrap(), [Action::Focus(WindowId(9))]);
        cfg.observe(Event::Close, Some((WindowId(9), &info)));
        cfg.dispatch_observers(true);
        assert!(cfg.callback(0).is_err());
    }

    #[test]
    fn a_metatable_cannot_reenter_the_settings_being_changed() {
        let script = "w.appearance(setmetatable({title_bars=true},
            {__index=function() w.layout {border=1} end}))";
        assert!(parse(script).unwrap().title_bars);
    }

    #[test]
    fn border_colors_are_opaque_and_override_independently() {
        let cfg = parse(
            "w.appearance { focused_border='#FF0000' }
             w.appearance { inactive_border='#1a00B2' }",
        )
        .unwrap();
        assert_eq!(cfg.focused_border, [255, 0, 0]);
        assert_eq!(cfg.inactive_border, [26, 0, 178]);
        assert!(!cfg.title_bars);
        assert_eq!(cfg.corner_radius, 0);
        let round = parse("w.appearance { corner_radius=12 } w.appearance { title_bars=true }");
        assert_eq!(round.unwrap().corner_radius, 12);
        let faded =
            parse("w.appearance { inactive_opacity=0.85 } w.appearance { focused_opacity=1 }")
                .unwrap();
        assert_eq!((faded.focused_opacity, faded.inactive_opacity), (1000, 850));
        assert_eq!((cfg.shadow_size, cfg.shadow_opacity), (0, 500));
        let raised = parse("w.appearance { shadow_size=24, shadow_opacity=0.35 }").unwrap();
        assert_eq!(cfg.blur_size, 0);
        let blurred = parse("w.appearance { blur_size=20 }").unwrap();
        assert_eq!(blurred.blur_size, 20);
        assert_eq!((raised.shadow_size, raised.shadow_opacity), (24, 350));
        assert!(cfg.x11 && !parse("w.x11(false)").unwrap().x11);
        assert!(
            parse("w.appearance { title_bars=true }")
                .unwrap()
                .title_bars
        );
        assert!(cfg.script.is_none());
    }

    #[test]
    fn reject_malformed_config_without_panics() {
        for source in [
            "w.appearance{border='green'}",
            "w.appearance{title_bars='no'}",
            "w.appearance{title_bars=0}",
            "w.appearance{corner_radius=-1}",
            "w.appearance{inactive_opacity=0.05}",
            "w.appearance{inactive_opacity=1.01}",
            "w.appearance{focused_opacity=0/0}",
            "w.appearance{focused_opacity='0.9'}",
            "w.appearance{opacity=0.9}",
            "w.appearance{corner_radius=65}",
            "w.appearance{shadow_size=65}",
            "w.appearance{blur_size=65}",
            "w.appearance{blur_size='20'}",
            "w.appearance{shadow_size=2.5}",
            "w.appearance{shadow_opacity=0}",
            "w.appearance{shadow_opacity=1.1}",
            "w.appearance{shadow=true}",
            "w.appearance{corner_radius=1.5}",
            "w.appearance{corner_radius='12'}",
            "w.appearance{corner_radius=true}",
            "w.x11()",
            "w.x11(1)",
            "w.x11{}",
            "w.appearance{focused_border='FFFFFF'}",
            "w.appearance{focused_border='#123'}",
            "w.appearance{inactive_border='#01ffGG'}",
            "w.appearance{inactive_border=42}",
            "w.appearance{inactive_border='#+12345'}",
            "w.on('open',function() end)",
            "w.on('window_open',true)",
            "w.on('window_close',print) w.on('window_close',print)",
            "w.rule{workspace=3}",
            "w.rule{app_id='term'}",
            "w.rule{app_id=3,workspace=1}",
            "w.rule{title='a',floating=1}",
            "w.rule{has_parent=true,workspace=0}",
            "w.rule{title='a',width_px=2,width=0.5}",
            "w.rule{app_id='a',height=1.01}",
            "w.rule{app_id='a',height_px=1.1}",
            "w.rule{app_id='a',widht=0.5}",
            "for i=1,257 do w.rule{app_id='a',workspace=i} end",
            "w.animation{duration=-1}",
            "w.animation{easing='bad'}",
            "w.mouse{move='Super+Right'}",
            "w.mouse{focus_follows_mouse=1}",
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
