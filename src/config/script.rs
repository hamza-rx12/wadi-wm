use super::{
    Action, Config, Key,
    events::Observers,
    rules::{Rule, ratio, size, workspace_number},
};
use crate::input::Axis;
use mlua::{
    Error, Function, HookTriggers, Lua, LuaOptions, Result, StdLib, Table, Value, Variadic,
    VmState, chunk::ChunkMode,
};
use std::{cell::Cell, collections::BTreeMap, path::Path};
use wadi::{desktop::Command, layout::Direction::*};

pub(super) struct Script {
    pub(super) lua: Lua,
    pub(super) observers: Observers,
    callbacks: Vec<Function>,
}

#[derive(Default)]
struct Builder {
    config: Config,
    builtins: Vec<(Function, Action)>,
    observers: Observers,
    // Keys belong to either config.keys (native) or this map. Assign dense
    // callback indices only once the script is done replacing bindings.
    custom: BTreeMap<Key, Function>,
}

impl Builder {
    fn unbind(&mut self, key: Key) {
        self.config.keys.remove(&key);
        self.custom.remove(&key);
    }

    fn bind(&mut self, key: Key, action: Function) -> Result<()> {
        self.unbind(key);
        if self.custom.len() + self.config.keys.len() >= 512 {
            return Err(Error::runtime("too many bindings"));
        }
        if let Some((_, builtin)) = self.builtins.iter().find(|(f, _)| *f == action) {
            self.config.keys.insert(key, builtin.clone());
        } else {
            self.custom.insert(key, action);
        }
        Ok(())
    }

    fn finish(self, lua: Lua) -> Config {
        let Self {
            mut config,
            custom,
            observers,
            ..
        } = self;
        if !custom.is_empty() || !observers.is_empty() {
            let mut callbacks = Vec::with_capacity(custom.len());
            for (key, function) in custom {
                config.keys.insert(key, Action::Callback(callbacks.len()));
                callbacks.push(function);
            }
            config.script = Some(Script {
                lua,
                callbacks,
                observers,
            });
        }
        config
    }
}

pub(super) fn budget(lua: &Lua, blocks: u32) -> Result<()> {
    let remaining = Cell::new(blocks);
    const EXHAUSTED: &str = "Lua instruction budget exceeded";
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(1000),
        move |lua, _| {
            if remaining.get() == 0 {
                // pcall can catch a hook error. Stop again at the very next
                // instruction so a retry loop cannot swallow every timeout.
                // Each independent callback installs a fresh budget.
                lua.set_hook(HookTriggers::new().every_nth_instruction(1), |_, _| {
                    Err(Error::runtime(EXHAUSTED))
                })?;
                return Err(Error::runtime(EXHAUSTED));
            }
            remaining.set(remaining.get() - 1);
            Ok(VmState::Continue)
        },
    )
}

impl Script {
    pub(super) fn parse(path: &Path, source: &str) -> Result<Config> {
        let lua = new_vm(path)?;
        let api = lua.create_table()?;
        let mut builder = Builder::default();
        register_builtins(&lua, &api, &mut builder)?;
        register_actions(&lua, &api)?;
        register_settings(&lua, &api)?;
        lua.register_module("wadi", api)?;
        lua.set_app_data(builder);
        budget(&lua, 1000)?;
        let result = lua
            .load(source)
            .set_mode(ChunkMode::Text)
            .set_name(format!("@{}", path.display()))
            .exec();
        let builder = lua.remove_app_data::<Builder>().ok_or_else(load_only)?;
        result?;
        Ok(builder.finish(lua))
    }

    pub(super) fn call(&self, index: usize) -> Result<Vec<Action>> {
        let function = self
            .callbacks
            .get(index)
            .ok_or_else(|| Error::runtime("stale callback"))?;
        budget(&self.lua, 100)?;
        self.lua.set_app_data(Vec::<Action>::new());
        let result = function.call::<()>(());
        let actions = self
            .lua
            .remove_app_data::<Vec<Action>>()
            .unwrap_or_default();
        result?;
        Ok(actions)
    }
}

fn new_vm(path: &Path) -> Result<Lua> {
    let libs = StdLib::MATH | StdLib::STRING | StdLib::TABLE | StdLib::UTF8 | StdLib::PACKAGE;
    let lua = Lua::new_with(libs, LuaOptions::default())?;
    lua.set_memory_limit(16 * 1024 * 1024)?;
    lua.load(include_str!("prelude.lua"))
        .set_name("=wadi prelude")
        .exec()?;
    let package: Table = lua.globals().get("package")?;
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let dir = dir
        .to_str()
        .ok_or_else(|| Error::runtime("module path must be UTF-8"))?;
    package.set("path", format!("{dir}/?.lua;{dir}/?/init.lua"))?;
    package.set("cpath", "")?;
    let read = lua.create_function(|_, path: String| {
        Ok(match super::read_source(Path::new(&path)) {
            Ok(source) => (source, None),
            Err(e) => (None, Some(format!("{path}: {e}"))),
        })
    })?;
    lua.load(include_str!("loader.lua"))
        .set_name("=wadi loader")
        .call::<()>(read)?;
    Ok(lua)
}

// Keep each function identity so bind() can compile a direct reference to
// an Action and a configuration with only native actions can release its VM.
fn register_builtins(lua: &Lua, api: &Table, builder: &mut Builder) -> Result<()> {
    use wadi::desktop::{OutputAction::*, WorkspaceStep};
    let mut register = |name: &str, action: Action| -> Result<()> {
        let command = action.clone();
        let function = lua.create_function(move |lua, (): ()| enqueue(lua, command.clone()))?;
        api.set(name, function.clone())?;
        builder.builtins.push((function, action));
        Ok(())
    };
    for (suffix, direction) in [("left", Left), ("right", Right), ("up", Up), ("down", Down)] {
        register(&format!("focus_{suffix}"), Action::Navigate(direction))?;
        register(
            &format!("move_{suffix}"),
            Action::Scroll(Command::Shift(direction)),
        )?;
        for (prefix, action) in [
            ("focus_output", Focus),
            ("move_to_output", MoveWindow),
            ("move_workspace_to_output", MoveWorkspace),
        ] {
            register(
                &format!("{prefix}_{suffix}"),
                Action::Scroll(Command::DirectionalOutput(direction, action)),
            )?;
        }
    }
    for (name, action) in [
        ("stack_left", Action::Scroll(Command::Stack)),
        ("split_right", Action::Scroll(Command::Split)),
        (
            "stack_or_split_left",
            Action::Scroll(Command::StackOrSplit(Left)),
        ),
        (
            "stack_or_split_right",
            Action::Scroll(Command::StackOrSplit(Right)),
        ),
        (
            "focus_next_output",
            Action::Scroll(Command::NextOutput(Focus)),
        ),
        (
            "move_to_next_output",
            Action::Scroll(Command::NextOutput(MoveWindow)),
        ),
        (
            "move_workspace_to_next_output",
            Action::Scroll(Command::NextOutput(MoveWorkspace)),
        ),
        (
            "next_workspace",
            Action::Scroll(Command::CycleWorkspace { forward: true }),
        ),
        (
            "previous_workspace",
            Action::Scroll(Command::CycleWorkspace { forward: false }),
        ),
        (
            "workspace_up",
            Action::Scroll(Command::StepWorkspace {
                step: WorkspaceStep::Up,
                carry: false,
            }),
        ),
        (
            "workspace_down",
            Action::Scroll(Command::StepWorkspace {
                step: WorkspaceStep::Down,
                carry: false,
            }),
        ),
        (
            "move_to_workspace_up",
            Action::Scroll(Command::StepWorkspace {
                step: WorkspaceStep::Up,
                carry: true,
            }),
        ),
        (
            "move_to_workspace_down",
            Action::Scroll(Command::StepWorkspace {
                step: WorkspaceStep::Down,
                carry: true,
            }),
        ),
        (
            "widen",
            Action::Scroll(Command::Resize(Axis::Horizontal, 64)),
        ),
        (
            "narrow",
            Action::Scroll(Command::Resize(Axis::Horizontal, -64)),
        ),
        (
            "next_column_width",
            Action::Scroll(Command::CycleWidth { forward: true }),
        ),
        (
            "previous_column_width",
            Action::Scroll(Command::CycleWidth { forward: false }),
        ),
        ("grow", Action::Scroll(Command::Resize(Axis::Vertical, 64))),
        (
            "shrink",
            Action::Scroll(Command::Resize(Axis::Vertical, -64)),
        ),
        ("reset_size", Action::Scroll(Command::ResetSize)),
        ("toggle_floating", Action::Scroll(Command::ToggleFloating)),
        ("switch_layer", Action::Scroll(Command::SwitchLayer)),
        ("toggle_fullscreen", Action::Fullscreen),
        ("close_window", Action::Close),
        ("stop", Action::Stop),
        ("reload", Action::Reload),
    ] {
        register(name, action)?;
    }
    Ok(())
}

fn register_actions(lua: &Lua, api: &Table) -> Result<()> {
    for (name, carry) in [("workspace", false), ("move_to_workspace", true)] {
        api.set(
            name,
            lua.create_function(move |lua, value: Value| {
                let number = workspace_number(value)?;
                enqueue(lua, Action::Scroll(Command::Workspace { number, carry }))
            })?,
        )?;
    }
    for (name, axis) in [
        ("column_width", Axis::Horizontal),
        ("window_height", Axis::Vertical),
    ] {
        for field in [name.to_string(), format!("{name}_px")] {
            api.set(
                field.clone(),
                lua.create_function(move |lua, value: Value| {
                    enqueue(
                        lua,
                        Action::Scroll(Command::SetSize(axis, size(&field, value)?)),
                    )
                })?,
            )?;
        }
    }
    api.set(
        "focus_window",
        lua.create_function(|lua, value: Value| match value {
            Value::Integer(id) if id > 0 => {
                enqueue(lua, Action::Focus(wadi::layout::WindowId(id as u64)))
            }
            _ => Err(Error::runtime("focus_window expects a positive window ID")),
        })?,
    )?;
    api.set(
        "spawn",
        lua.create_function(|lua, args: Variadic<Value>| {
            if !(1..=128).contains(&args.len()) {
                return Err(Error::runtime(
                    "spawn expects a program and up to 127 arguments",
                ));
            }
            // Check the Lua strings before copying them into Rust. The same
            // large Lua string can appear in many argument slots.
            let mut argv = Vec::with_capacity(args.len());
            for (i, value) in args.into_iter().enumerate() {
                let Value::String(arg) = value else {
                    return Err(Error::runtime(format!(
                        "spawn argument {} must be a string",
                        i + 1
                    )));
                };
                let bytes = arg.as_bytes();
                if i == 0 && bytes.is_empty() {
                    return Err(Error::runtime("spawn requires a nonempty program name"));
                }
                if bytes.len() > 4096 || bytes.contains(&0) {
                    return Err(Error::runtime(format!(
                        "spawn argument {} exceeds 4096 bytes or contains a NUL",
                        i + 1
                    )));
                }
                argv.push(arg.to_str()?.to_owned());
            }
            enqueue(lua, Action::Spawn(argv))
        })?,
    )?;
    Ok(())
}

fn register_settings(lua: &Lua, api: &Table) -> Result<()> {
    api.set(
        "layout",
        lua.create_function(|lua, table: Table| {
            let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
            layout(&mut builder.config, table)
        })?,
    )?;
    api.set(
        "rule",
        lua.create_function(|lua, table: Table| {
            let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
            if builder.config.rules.len() >= 256 {
                return Err(Error::runtime("too many window rules"));
            }
            builder.config.rules.push(Rule::parse(table)?);
            Ok(())
        })?,
    )?;
    api.set(
        "on",
        lua.create_function(|lua, (name, handler): (String, Function)| {
            lua.app_data_mut::<Builder>()
                .ok_or_else(load_only)?
                .observers
                .register(&name, handler)
        })?,
    )?;
    api.set("animation", lua.create_function(animation)?)?;
    api.set("appearance", lua.create_function(appearance)?)?;
    api.set("keyboard", lua.create_function(keyboard)?)?;
    api.set("mouse", lua.create_function(mouse)?)?;
    api.set(
        "bind",
        lua.create_function(|lua, (spec, action): (String, Function)| {
            let key = Key::parse(&spec).map_err(Error::runtime)?;
            lua.app_data_mut::<Builder>()
                .ok_or_else(load_only)?
                .bind(key, action)
        })?,
    )?;
    api.set(
        "unbind",
        lua.create_function(|lua, spec: String| {
            let key = Key::parse(&spec).map_err(Error::runtime)?;
            lua.app_data_mut::<Builder>()
                .ok_or_else(load_only)?
                .unbind(key);
            Ok(())
        })?,
    )?;
    Ok(())
}

fn load_only() -> Error {
    Error::runtime("this operation is only available during configuration")
}

fn enqueue(lua: &Lua, action: Action) -> Result<()> {
    let mut actions = lua
        .app_data_mut::<Vec<Action>>()
        .ok_or_else(|| Error::runtime("actions require a key callback"))?;
    if actions.len() >= 64 {
        return Err(Error::runtime("too many actions in one callback"));
    }
    actions.push(action);
    Ok(())
}

fn column_widths(value: Value) -> Result<Vec<u16>> {
    let invalid = || Error::runtime("layout.column_widths expects an array of 1 to 64 ratios");
    let Value::Table(table) = value else {
        return Err(invalid());
    };
    let len = table.raw_len();
    if !(1..=64).contains(&len) {
        return Err(invalid());
    }
    // Lua's length operator can skip holes. Check all keys and use zero
    // (outside the accepted ratio range) to detect missing entries.
    let mut widths = vec![0; len];
    for pair in table.pairs::<Value, Value>() {
        let (key, value) = pair?;
        let Value::Integer(i) = key else {
            return Err(invalid());
        };
        if !(1..=len as i64).contains(&i) {
            return Err(invalid());
        }
        widths[i as usize - 1] = ratio(&format!("layout.column_widths[{i}]"), value)?;
    }
    if widths.contains(&0) {
        return Err(invalid());
    }
    if !widths.is_sorted_by(|a, b| a < b) {
        return Err(Error::runtime(
            "layout.column_widths must increase strictly after rounding to thousandths",
        ));
    }
    Ok(widths)
}

fn layout(config: &mut Config, table: Table) -> Result<()> {
    let mut options = config.layout;
    let mut presets = None;
    let mut width_set = false;
    for pair in table.pairs::<String, Value>() {
        let (name, value) = pair?;
        let pixels = |max| match value {
            Value::Integer(n) if (0..=max).contains(&n) => Ok(n as i32),
            _ => Err(Error::runtime(format!(
                "layout.{name} must be an integer in 0..={max}"
            ))),
        };
        match name.as_str() {
            "gaps" => options.gap = pixels(4096)?,
            "margin" => options.margin = pixels(4096)?,
            "border" => options.border = pixels(256)?,
            "column_widths" => presets = Some(column_widths(value)?),
            "center_focused_column" => match value {
                Value::Boolean(enabled) => options.center = enabled,
                _ => {
                    return Err(Error::runtime(
                        "layout.center_focused_column must be boolean",
                    ));
                }
            },
            "default_column_width" | "column_width_px" => {
                if width_set {
                    return Err(Error::runtime(
                        "choose either default_column_width or column_width_px",
                    ));
                }
                width_set = true;
                options.width = size(&name, value)?;
            }
            _ => return Err(Error::runtime(format!("unknown layout option {name:?}"))),
        }
    }
    config.layout = options;
    if let Some(widths) = presets {
        config.column_widths = widths;
    }
    Ok(())
}

fn appearance(lua: &Lua, table: Table) -> Result<()> {
    let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
    let mut focused = builder.config.focused_border;
    let mut inactive = builder.config.inactive_border;
    for pair in table.pairs::<String, String>() {
        let (field, color) = pair?;
        let rgb = color
            .strip_prefix('#')
            .filter(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|s| u32::from_str_radix(s, 16).ok())
            .ok_or_else(|| Error::runtime(format!("appearance.{field} must be #RRGGBB")))?;
        let [_, r, g, b] = rgb.to_be_bytes();
        match field.as_str() {
            "focused_border" => focused = [r, g, b],
            "inactive_border" => inactive = [r, g, b],
            _ => {
                return Err(Error::runtime(format!(
                    "unknown appearance option {field:?}"
                )));
            }
        }
    }
    builder.config.focused_border = focused;
    builder.config.inactive_border = inactive;
    Ok(())
}

fn keyboard(lua: &Lua, table: Table) -> Result<()> {
    use std::time::Duration;
    let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
    let mut repeat = builder.config.repeat;
    for pair in table.pairs::<String, Value>() {
        let (field, value) = pair?;
        match (field.as_str(), value) {
            ("repeat_delay", Value::Integer(ms @ 100..=5000)) => {
                repeat.delay = Duration::from_millis(ms as u64);
            }
            ("repeat_rate", Value::Integer(0)) => repeat.interval = None,
            ("repeat_rate", Value::Integer(hz @ 1..=60)) => {
                repeat.interval = Some(Duration::from_secs(1) / hz as u32);
            }
            _ => {
                return Err(Error::runtime(format!(
                    "invalid keyboard.{field} (expected integer repeat_rate 0..60 Hz or repeat_delay 100..5000 ms)"
                )));
            }
        }
    }
    builder.config.repeat = repeat;
    Ok(())
}

fn mouse(lua: &Lua, table: Table) -> Result<()> {
    use xkbcommon::xkb::keysyms::{KEY_Left as LEFT, KEY_Right as RIGHT};
    let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
    let mut settings = builder.config.mouse;
    for pair in table.pairs::<String, Value>() {
        let (field, value) = pair?;
        if field == "focus_follows_mouse" {
            let Value::Boolean(enabled) = value else {
                return Err(Error::runtime("mouse.focus_follows_mouse must be boolean"));
            };
            settings.focus_follows_mouse = enabled;
            continue;
        }
        let binding = match value {
            Value::Boolean(false) => None,
            Value::String(s) => {
                let mut key = Key::parse(&s.to_str()?).map_err(Error::runtime)?;
                key.symbol = match key.symbol {
                    LEFT => 0x110,
                    RIGHT => 0x111,
                    _ => return Err(Error::runtime("expected Left or Right mouse button")),
                };
                Some(key)
            }
            _ => return Err(Error::runtime("expected a mouse binding or false")),
        };
        match field.as_str() {
            "move" => settings.move_window = binding,
            "resize" => settings.resize = binding,
            _ => return Err(Error::runtime(format!("unknown mouse option {field:?}"))),
        }
    }
    if settings.move_window.is_some() && settings.move_window == settings.resize {
        return Err(Error::runtime(
            "move and resize cannot share a mouse binding",
        ));
    }
    builder.config.mouse = settings;
    Ok(())
}

fn animation(lua: &Lua, table: Table) -> Result<()> {
    use wadi::layout::motion::Easing;
    let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
    let mut settings = builder.config.animation;
    for pair in table.pairs::<String, Value>() {
        let (name, value) = pair?;
        match (name.as_str(), value) {
            ("enabled", Value::Boolean(b)) => settings.enabled = b,
            ("duration", Value::Integer(ms)) if (0..=2000).contains(&ms) => {
                settings.duration = std::time::Duration::from_millis(ms as u64)
            }
            ("easing", Value::String(s)) => {
                settings.easing = match s.to_str()?.as_ref() {
                    "linear" => Easing::Linear,
                    "ease_out_cubic" => Easing::EaseOutCubic,
                    _ => return Err(Error::runtime("expected linear or ease_out_cubic")),
                }
            }
            _ => {
                return Err(Error::runtime(format!(
                    "invalid animation.{name} (expected enabled boolean, duration 0..2000 ms or easing name)"
                )));
            }
        }
    }
    builder.config.animation = settings;
    Ok(())
}
