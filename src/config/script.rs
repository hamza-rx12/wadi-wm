use super::{Action, Config, Key};
use crate::input::Axis;
use mlua::{
    Error, Function, HookTriggers, Lua, LuaOptions, Result, StdLib, Table, Value, Variadic,
    VmState, chunk::ChunkMode,
};
use std::{cell::Cell, path::Path};
use wadi::layout::{Direction::*, Options, Size};

pub(super) struct Script {
    lua: Lua,
    callbacks: Vec<Function>,
}

#[derive(Default)]
struct Builder {
    config: Config,
    builtins: Vec<(Function, Action)>,
    callbacks: Vec<Function>,
}

fn budget(lua: &Lua, blocks: u32) -> Result<()> {
    let remaining = Cell::new(blocks);
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(1000),
        move |_, _| {
            if remaining.get() == 0 {
                return Err(Error::runtime("Lua instruction budget exceeded"));
            }
            remaining.set(remaining.get() - 1);
            Ok(VmState::Continue)
        },
    )
}

impl Script {
    pub(super) fn parse(path: &Path, source: &str) -> Result<Config> {
        let libs = StdLib::MATH | StdLib::STRING | StdLib::TABLE | StdLib::UTF8 | StdLib::PACKAGE;
        let lua = Lua::new_with(libs, LuaOptions::default())?;
        lua.set_memory_limit(16 * 1024 * 1024)?;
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
        let api = lua.create_table()?;
        let mut builder = Builder::default();
        for (name, action) in [
            ("focus_left", Action::Navigate(Left)),
            ("focus_right", Action::Navigate(Right)),
            ("focus_up", Action::Navigate(Up)),
            ("focus_down", Action::Navigate(Down)),
            ("move_left", Action::Shift(Left)),
            ("move_right", Action::Shift(Right)),
            ("move_up", Action::Shift(Up)),
            ("move_down", Action::Shift(Down)),
            ("stack_left", Action::Stack),
            ("split_right", Action::Split),
            ("focus_next_output", Action::NextOutput { carry: false }),
            ("move_to_next_output", Action::NextOutput { carry: true }),
            ("move_workspace_to_next_output", Action::TransferWorkspace),
            ("next_workspace", Action::CycleWorkspace { forward: true }),
            (
                "previous_workspace",
                Action::CycleWorkspace { forward: false },
            ),
            ("widen", Action::Resize(Axis::Horizontal, 64)),
            ("narrow", Action::Resize(Axis::Horizontal, -64)),
            ("grow", Action::Resize(Axis::Vertical, 64)),
            ("shrink", Action::Resize(Axis::Vertical, -64)),
            ("reset_size", Action::ResetSize),
            ("toggle_floating", Action::ToggleFloating),
            ("switch_layer", Action::SwitchLayer),
            ("toggle_fullscreen", Action::Fullscreen),
            ("close_window", Action::Close),
            ("stop", Action::Stop),
            ("reload", Action::Reload),
        ] {
            let command = action.clone();
            let function = lua.create_function(move |lua, (): ()| enqueue(lua, command.clone()))?;
            api.set(name, function.clone())?;
            builder.builtins.push((function, action));
        }
        api.set(
            "layout",
            lua.create_function(|lua, table: Table| {
                let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
                builder.config.layout = layout(builder.config.layout, table)?;
                Ok(())
            })?,
        )?;
        for (name, carry) in [("workspace", false), ("move_to_workspace", true)] {
            api.set(
                name,
                lua.create_function(move |lua, number: u32| {
                    if number == 0 {
                        return Err(Error::runtime("workspace numbers start at 1"));
                    }
                    enqueue(lua, Action::Workspace { number, carry })
                })?,
            )?;
        }
        for (name, axis) in [
            ("column_width", Axis::Horizontal),
            ("window_height", Axis::Vertical),
        ] {
            api.set(
                name,
                lua.create_function(move |lua, ratio: f64| {
                    if !(0.001..=1.0).contains(&ratio) {
                        return Err(Error::runtime("ratio must be between 0.001 and 1"));
                    }
                    enqueue(
                        lua,
                        Action::SetSize(axis, Size::Ratio((ratio * 1000.0).round() as u16)),
                    )
                })?,
            )?;
            api.set(
                format!("{name}_px"),
                lua.create_function(move |lua, px: i32| {
                    if !(1..=65535).contains(&px) {
                        return Err(Error::runtime("expected 1 to 65535 pixels"));
                    }
                    enqueue(lua, Action::SetSize(axis, Size::Pixels(px)))
                })?,
            )?;
        }
        api.set("animation", lua.create_function(animation)?)?;
        api.set("mouse", lua.create_function(mouse)?)?;
        api.set("bind", lua.create_function(bind)?)?;
        api.set(
            "unbind",
            lua.create_function(|lua, spec: String| {
                let key = Key::parse(&spec).map_err(Error::runtime)?;
                lua.app_data_mut::<Builder>()
                    .ok_or_else(load_only)?
                    .config
                    .keys
                    .remove(&key);
                Ok(())
            })?,
        )?;
        api.set(
            "spawn",
            lua.create_function(|lua, args: Variadic<String>| {
                if args.is_empty()
                    || args[0].is_empty()
                    || args.len() > 128
                    || args.iter().any(|a| a.contains('\0') || a.len() > 4096)
                {
                    return Err(Error::runtime(
                        "spawn expects a program and optional arguments",
                    ));
                }
                enqueue(lua, Action::Spawn(args.into_iter().collect()))
            })?,
        )?;
        lua.register_module("wadi", api)?;
        lua.set_app_data(builder);
        budget(&lua, 1000)?;
        let result = lua
            .load(source)
            .set_mode(ChunkMode::Text)
            .set_name(format!("@{}", path.display()))
            .exec();
        let Builder {
            mut config,
            callbacks,
            ..
        } = lua.remove_app_data::<Builder>().ok_or_else(load_only)?;
        result?;
        if !callbacks.is_empty() {
            config.script = Some(Self { lua, callbacks });
        }
        Ok(config)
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

fn load_only() -> Error {
    Error::runtime("this operation is only available during configuration")
}

fn enqueue(lua: &Lua, action: Action) -> Result<()> {
    let mut actions = lua
        .app_data_mut::<Vec<Action>>()
        .ok_or_else(|| Error::runtime("actions require a callback"))?;
    if actions.len() >= 64 {
        return Err(Error::runtime("too many actions in one callback"));
    }
    actions.push(action);
    Ok(())
}

fn bind(lua: &Lua, (spec, action): (String, Function)) -> Result<()> {
    let key = Key::parse(&spec).map_err(Error::runtime)?;
    let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
    if builder.callbacks.len() >= 512 || builder.config.keys.len() >= 512 {
        return Err(Error::runtime("too many bindings"));
    }
    let command = if let Some((_, builtin)) = builder.builtins.iter().find(|(f, _)| *f == action) {
        builtin.clone()
    } else {
        builder.callbacks.push(action);
        Action::Callback(builder.callbacks.len() - 1)
    };
    builder.config.keys.insert(key, command);
    Ok(())
}

fn layout(mut options: Options, table: Table) -> Result<Options> {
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
                options.width = if name == "column_width_px" {
                    let n = pixels(65535)?;
                    if n == 0 {
                        return Err(Error::runtime("column_width_px must be positive"));
                    }
                    Size::Pixels(n)
                } else {
                    let ratio = match value {
                        Value::Integer(n) => n as f64,
                        Value::Number(n) => n,
                        _ => 0.0,
                    };
                    if !(0.001..=1.0).contains(&ratio) {
                        return Err(Error::runtime(
                            "layout.default_column_width must be in 0.001..=1",
                        ));
                    }
                    Size::Ratio((ratio * 1000.0).round() as u16)
                };
            }
            _ => return Err(Error::runtime(format!("unknown layout option {name:?}"))),
        }
    }
    Ok(options)
}

fn mouse(lua: &Lua, table: Table) -> Result<()> {
    use xkbcommon::xkb::keysyms::{KEY_Left as LEFT, KEY_Right as RIGHT};
    let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
    let settings = &mut builder.config.mouse;
    for pair in table.pairs::<String, Value>() {
        let (field, value) = pair?;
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
