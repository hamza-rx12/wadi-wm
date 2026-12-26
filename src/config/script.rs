use super::{
    Action, Config, Key,
    events::Observers,
    rules::{Rule, ratio, size, workspace_number},
};
use crate::input::{Axis, Press};
use mlua::{
    Error, Function, HookTriggers, Lua, LuaOptions, Result, StdLib, Table, Value, Variadic,
    VmState, chunk::ChunkMode,
};
use std::{
    cell::Cell,
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use wadi::{
    desktop::Command,
    wm::descriptor::{MAX_PRESETS, Value as Setting},
};

pub(super) struct Script {
    pub(super) lua: Lua,
    pub(super) observers: Observers,
    callbacks: Vec<Function>,
}

#[derive(Default)]
struct Builder {
    config: Config,
    factories: Vec<(Table, String)>,
    policy: Option<super::policy::LuaPolicy>,
    attempted_policy: bool,
    selected: Option<(Table, String)>,
    /// The folder of the file that called wadi.use.
    selected_in: PathBuf,
    /// Folders for wadi.lua, the nearest first and the root last.
    dirs: Vec<PathBuf>,
    /// Installed plugins.
    shared: Vec<PathBuf>,
    choice: Option<super::Choice>,
    /// A setup that failed halfway, even if the script caught the error.
    broken: Option<String>,
    scrolling_layout: bool,
    explicit: std::collections::BTreeSet<Key>,
    builtins: Vec<(Function, Action)>,
    observers: Observers,
    // Keys belong to either config.keys (native) or this map. Assign dense
    // callback indices only once the script is done replacing bindings.
    custom: BTreeMap<Key, Function>,
}

/// The compositor receives every bound program in one message.
const MAX_PROGRAM_BYTES: usize = 16 * 1024;

enum Target {
    Function(Function),
    Program(Vec<String>),
}

impl Builder {
    fn instance(&mut self, lua: &Lua, id: &str) -> Result<Table> {
        if self.factories.len() >= 64 {
            return Err(Error::runtime("too many policy instances"));
        }
        let table = lua.create_table()?;
        self.factories.push((table.clone(), id.into()));
        Ok(table)
    }

    fn unbind(&mut self, key: Key) -> Result<()> {
        if key == Key::RECOVERY {
            return Err(Error::runtime(
                "Super+Ctrl+Shift+Escape is reserved for native recovery",
            ));
        }
        self.config.keys.remove(&key);
        self.config.presses.remove(&key);
        self.custom.remove(&key);
        self.explicit.remove(&key);
        Ok(())
    }

    fn bind(&mut self, key: Key, target: Target, press: Press) -> Result<()> {
        let native = match &target {
            Target::Program(argv) => Some(Action::Spawn(argv.clone())),
            Target::Function(f) => self
                .builtins
                .iter()
                .find(|(g, _)| g == f)
                .map(|(_, action)| action.clone()),
        };
        press.check(native.as_ref()).map_err(Error::runtime)?;
        self.unbind(key)?;
        self.explicit.insert(key);
        if self.custom.len() + self.config.keys.len() >= 512 {
            return Err(Error::runtime("too many bindings"));
        }
        match (native, target) {
            (Some(action), _) => {
                self.config.keys.insert(key, action);
                if self.config.program_bytes() > MAX_PROGRAM_BYTES {
                    return Err(Error::runtime(
                        "programs in bindings exceed 16 KiB in total. Put long commands in a script",
                    ));
                }
            }
            (None, Target::Function(function)) => {
                self.custom.insert(key, function);
            }
            (None, Target::Program(_)) => {}
        }
        if press != Press::default() {
            self.config.presses.insert(key, press);
        }
        Ok(())
    }

    fn select(&mut self) -> Result<()> {
        let Some((table, id)) = self.selected.take() else {
            return Ok(());
        };
        if id == "scrolling" {
            if table.contains_key("border")? {
                return Err(Error::runtime("use layout.border for shared borders"));
            }
            return layout(&mut self.config, table);
        }
        if self.scrolling_layout || !self.config.rules.is_empty() {
            return Err(Error::runtime(format!(
                "{id} does not support scrolling layout options or placement rules"
            )));
        }
        for key in &self.explicit {
            if let Some(Action::Scroll(c)) = self.config.keys.get(key) {
                return Err(Error::runtime(format!(
                    "{id} unsupported scrolling action {c:?}"
                )));
            }
        }
        self.config
            .keys
            .retain(|_, a| !matches!(a, Action::Scroll(_)));
        if id != "floating_rust" {
            let policy = self
                .policy
                .take()
                .ok_or_else(|| Error::runtime("missing Lua policy"))?;
            let settings = policy.settings(table, self.config.layout.border)?;
            self.config.lua = Some(Box::new((policy, settings)));
            return Ok(());
        }
        let definition = crate::floating_rust::definition().map_err(Error::runtime)?;
        let entries = super::policy::schema::options(&id, definition.schema().fields(), table)?;
        self.config.floating = Some(
            crate::floating_rust::Settings::new(&entries, self.config.layout.border)
                .map_err(Error::runtime)?,
        );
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

#[cfg(test)]
thread_local! {
    pub(crate) static LUA_ENTRIES: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn budget(lua: &Lua, blocks: u32) -> Result<()> {
    #[cfg(test)]
    LUA_ENTRIES.with(|count| count.set(count.get() + 1));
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
    pub(super) fn parse(
        path: &Path,
        source: &str,
        choice: Option<&super::Choice>,
    ) -> Result<Config> {
        let (lua, scoped) = new_vm(path)?;
        let root = path.parent().unwrap_or(Path::new(".")).to_owned();
        let api = lua.create_table()?;
        let mut builder = Builder {
            dirs: vec![root.clone()],
            shared: super::shared_dirs(),
            choice: choice.cloned(),
            ..Builder::default()
        };
        register_builtins(&lua, &api, &mut builder)?;
        register_actions(&lua, &api)?;
        register_settings(&lua, &api)?;
        register_selection(&lua, &api)?;
        register_setups(&lua, &api, &root, &scoped)?;
        lua.register_module("wadi", api)?;
        lua.set_app_data(builder);
        budget(&lua, 1000)?;
        let result = lua
            .load(source)
            .set_mode(ChunkMode::Text)
            .set_name(format!("@{}", path.display()))
            .exec()
            // This computer's settings win over any setup.
            .and_then(|()| run_part(&lua, &scoped, root.join("local")).map(drop));
        let mut builder = lua.remove_app_data::<Builder>().ok_or_else(load_only)?;
        result?;
        if let Some(error) = builder.broken.take() {
            return Err(Error::runtime(error));
        }
        if builder.config.setup.is_none()
            && let Some(name) = builder.config.reachable.first()
        {
            return Err(Error::runtime(format!(
                "wadi.switch_setup({name:?}) needs wadi.setup in the main file"
            )));
        }
        // These need every part, so Lua no longer knows the line. A main file
        // has any name, and the caller adds that one.
        let place = if builder.selected_in == root {
            String::new()
        } else {
            format!("{}: ", builder.selected_in.join("init.lua").display())
        };
        builder.select().map_err(|e| {
            let text = match &e {
                Error::RuntimeError(text) => text.clone(),
                other => other.to_string(),
            };
            Error::runtime(format!("{place}{text}"))
        })?;
        builder
            .config
            .keyboard
            .validate()
            .map_err(|e| Error::runtime(format!("keyboard{}: {e}", builder.config.setup_note())))?;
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

pub(super) fn base_vm(extra: StdLib) -> Result<Lua> {
    let libs = StdLib::MATH | StdLib::STRING | StdLib::TABLE | StdLib::UTF8 | extra;
    let lua = Lua::new_with(libs, LuaOptions::default())?;
    lua.set_memory_limit(16 * 1024 * 1024)?;
    lua.load(include_str!("prelude.lua"))
        .set_name("=wadi prelude")
        .exec()?;
    Ok(lua)
}

/// The function runs a chunk with modules of its own folder.
fn new_vm(path: &Path) -> Result<(Lua, Function)> {
    let lua = base_vm(StdLib::PACKAGE)?;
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
    let scoped = lua
        .load(include_str!("loader.lua"))
        .set_name("=wadi loader")
        .call(read)?;
    Ok((lua, scoped))
}

/// Run DIR/init.lua as a part of this configuration. False if there is none.
fn run_part(lua: &Lua, scoped: &Function, dir: PathBuf) -> Result<bool> {
    let path = dir.join("init.lua");
    let source = super::read_source(&path)
        .map_err(|e| Error::runtime(format!("{}: {e}", path.display())))?;
    let Some(source) = source else {
        return Ok(false);
    };
    let folder = dir
        .to_str()
        .ok_or_else(|| Error::runtime("module path must be UTF-8"))?;
    let chunk = lua
        .load(source)
        .set_mode(ChunkMode::Text)
        .set_name(format!("@{}", path.display()))
        .into_function()?;
    let enter = |dirs: &mut Vec<PathBuf>| dirs.insert(0, dir.clone());
    enter(&mut lua.app_data_mut::<Builder>().ok_or_else(load_only)?.dirs);
    scoped.call::<()>((folder, chunk))?;
    lua.app_data_mut::<Builder>()
        .ok_or_else(load_only)?
        .dirs
        .remove(0);
    Ok(true)
}

fn register_setups(lua: &Lua, api: &Table, root: &Path, scoped: &Function) -> Result<()> {
    // Yours come first, so an update cannot replace one by adding its name.
    let mut dirs = vec![root.to_owned()];
    dirs.extend(super::shared_dirs());
    let find = move |name: &str| super::find(&dirs, "setups", name);
    let mine = root.join("setups");
    let missing = move |name: &str| {
        Error::runtime(format!(
            "setup {name:?} not found, expected {} or a shipped one from wadi --list",
            mine.join(name).join("init.lua").display()
        ))
    };
    let scoped = scoped.clone();
    let (locate, absent) = (find.clone(), missing.clone());
    api.set(
        "setup",
        lua.create_function(move |lua, name: String| {
            check_name("setup", &name)?;
            let running = {
                let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
                if builder.dirs.len() > 1 {
                    return Err(Error::runtime(
                        "only the main file chooses a setup, not a setup or local/init.lua",
                    ));
                }
                if builder.config.setup.is_some() {
                    return Err(Error::runtime("choose one setup"));
                }
                let setup = super::Choice::pick(builder.choice.as_ref(), name, |name| {
                    locate(name).is_some()
                });
                builder.broken = Some(format!("setup {:?} did not load", setup.running));
                builder.config.setup.insert(setup).running.clone()
            };
            let result = locate(&running)
                .and_then(|path| path.parent().map(Path::to_owned))
                .ok_or_else(|| absent(&running))
                .and_then(|dir| run_part(lua, &scoped, dir).map(drop));
            let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
            builder.broken = result.as_ref().err().map(ToString::to_string);
            result
        })?,
    )?;
    api.set(
        "switch_setup",
        lua.create_function(move |lua, name: String| {
            check_name("setup", &name)?;
            let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
            // Better now than when the key does nothing.
            if find(&name).is_none() {
                return Err(missing(&name));
            }
            let action = Action::Setup(name.clone());
            let command = action.clone();
            let function = lua.create_function(move |lua, (): ()| enqueue(lua, command.clone()))?;
            builder.config.reachable.insert(name);
            builder.builtins.push((function.clone(), action));
            Ok(function)
        })?,
    )?;
    Ok(())
}

// Keep each function identity so bind() can compile a direct reference to
// an Action and a configuration with only native actions can release its VM.
fn register_builtins(lua: &Lua, api: &Table, builder: &mut Builder) -> Result<()> {
    let mut register = |name: &str, action: Action| -> Result<()> {
        let command = action.clone();
        let function = lua.create_function(move |lua, (): ()| enqueue(lua, command.clone()))?;
        api.set(name, function.clone())?;
        builder.builtins.push((function, action));
        Ok(())
    };
    for (name, direction) in wadi::wm::descriptor::COMMON {
        register(name, Action::Navigate(direction))?;
    }
    let scrolling = wadi::desktop::scrolling_definition().map_err(Error::runtime)?;
    for (name, command) in scrolling.actions() {
        register(name, Action::Scroll(command))?;
    }
    for (name, action) in [
        ("toggle_fullscreen", Action::Fullscreen),
        ("close_window", Action::Close),
        ("stop", Action::Stop),
        ("reload", Action::Reload),
        ("lock", Action::Lock),
        ("displays_off", Action::DisplaysOff),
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
            enqueue(lua, Action::Spawn(program(args.into())?))
        })?,
    )?;
    Ok(())
}

fn program(args: Vec<Value>) -> Result<Vec<String>> {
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
    Ok(argv)
}

/// A binding runs a function, or a program written as a list of strings.
fn target(action: Value) -> Result<Target> {
    match action {
        Value::Function(f) => Ok(Target::Function(f)),
        Value::Table(list) => {
            let args = list.sequence_values().collect::<Result<Vec<Value>>>()?;
            if args.len() != list.pairs::<Value, Value>().count() {
                return Err(Error::runtime("a program must be a plain list of strings"));
            }
            Ok(Target::Program(program(args)?))
        }
        _ => Err(Error::runtime(
            "bind expects a function or a program such as { \"foot\", \"-e\", \"htop\" }",
        )),
    }
}

fn press(options: Option<Table>) -> Result<Press> {
    let mut press = Press::default();
    for pair in options.iter().flat_map(|t| t.pairs::<String, Value>()) {
        match pair? {
            (name, Value::Boolean(on)) if name == "repeating" => press.repeating = on,
            (name, Value::Boolean(on)) if name == "locked" => press.locked = on,
            (name, _) => {
                return Err(Error::runtime(format!(
                    "invalid binding option {name} (expected repeating or locked, true or false)"
                )));
            }
        }
    }
    Ok(press)
}

fn resolve<C: Copy>(
    definition: &wadi::wm::descriptor::Definition<C>,
    name: &str,
    command: impl FnOnce(C) -> Action,
) -> Result<Action> {
    use wadi::wm::descriptor::{Binding, Source};
    match definition
        .resolve(name, Source::Explicit)
        .map_err(Error::runtime)?
    {
        Some(Binding::Command(c)) => Ok(command(c)),
        Some(Binding::Navigate(d)) => Ok(Action::Navigate(d)),
        None => Err(Error::runtime("missing action")),
    }
}

/// Plugins that are part of the program.
pub const BUILT_IN: [&str; 2] = ["scrolling", "floating_rust"];

fn check_name(kind: &str, name: &str) -> Result<()> {
    if super::setup::valid(name) {
        return Ok(());
    }
    Err(Error::runtime(format!(
        "invalid {kind} name {name:?} (use letters, digits, - and _)"
    )))
}

/// A settings table for the policy in this file.
fn policy(lua: &Lua, path: PathBuf) -> Result<Table> {
    let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
    if let Some(policy) = &builder.policy
        && policy.path == path
    {
        let id = policy.definition.schema().id().to_owned();
        return builder.instance(lua, &id);
    }
    // A caught load error must not buy another VM and fresh budget.
    if std::mem::replace(&mut builder.attempted_policy, true) {
        return Err(Error::runtime(
            "only one Lua policy load attempt per configuration",
        ));
    }
    let policy = super::policy::LuaPolicy::load(&path).map_err(|error| {
        Error::runtime(format!(
            "{:.256}: {}",
            path.to_string_lossy(),
            super::policy::diagnostic_text(error)
        ))
    })?;
    let table = builder.instance(lua, policy.definition.schema().id())?;
    builder.policy = Some(policy);
    Ok(table)
}

fn register_selection(lua: &Lua, api: &Table) -> Result<()> {
    api.set(
        "lua",
        lua.create_function(|lua, file: String| {
            // A setup may bring its own policy or use one next to the main file.
            let path = {
                let builder = lua.app_data_ref::<Builder>().ok_or_else(load_only)?;
                let places = || builder.dirs.iter().map(|dir| dir.join(&file));
                places()
                    .find(|path| path.exists())
                    .or_else(|| places().next())
                    .ok_or_else(load_only)?
            };
            policy(lua, path)
        })?,
    )?;
    api.set(
        "plugin",
        lua.create_function(|lua, name: String| {
            check_name("plugin", &name)?;
            let found = {
                let builder = lua.app_data_ref::<Builder>().ok_or_else(load_only)?;
                let dirs = builder.dirs.iter().chain(&builder.shared);
                super::find(dirs, "plugins", &name)
            };
            if BUILT_IN.contains(&name.as_str()) {
                if let Some(path) = found {
                    return Err(Error::runtime(format!(
                        "{} has the name of a built-in plugin, rename its folder",
                        path.display()
                    )));
                }
                let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
                return builder.instance(lua, &name);
            }
            let path = found.ok_or_else(|| {
                Error::runtime(format!(
                    "plugin {name:?} not found, wadi --list shows all of them"
                ))
            })?;
            policy(lua, path)
        })?,
    )?;
    for id in BUILT_IN {
        let module = lua.create_table()?;
        module.set(
            "new",
            lua.create_function(move |lua, (): ()| {
                lua.app_data_mut::<Builder>()
                    .ok_or_else(load_only)?
                    .instance(lua, id)
            })?,
        )?;
        lua.register_module(&format!("wadi.wm.{id}"), module)?;
    }
    api.set(
        "use",
        lua.create_function(|lua, table: Table| {
            let mut b = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
            if b.selected.is_some() {
                return Err(Error::runtime("choose one policy"));
            }
            let item = b
                .factories
                .iter()
                .find(|(t, _)| t.to_pointer() == table.to_pointer())
                .ok_or_else(|| Error::runtime("wadi.use expects a policy factory result"))?
                .clone();
            b.selected = Some(item);
            b.selected_in = b.dirs.first().cloned().unwrap_or_default();
            Ok(())
        })?,
    )?;
    api.set(
        "action",
        lua.create_function(|lua, name: String| {
            let mut b = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
            let id = b
                .selected
                .as_ref()
                .map_or("scrolling", |(_, id)| id.as_str());
            let action = match id {
                "scrolling" => resolve(
                    &wadi::desktop::scrolling_definition().map_err(Error::runtime)?,
                    &name,
                    Action::Scroll,
                )?,
                "floating_rust" => resolve(
                    &crate::floating_rust::definition().map_err(Error::runtime)?,
                    &name,
                    Action::Float,
                )?,
                _ => {
                    let policy = b
                        .policy
                        .as_ref()
                        .ok_or_else(|| Error::runtime("missing Lua policy"))?;
                    resolve(&policy.definition, &name, Action::Lua)?
                }
            };
            let command = action.clone();
            let f = lua.create_function(move |lua, (): ()| enqueue(lua, command.clone()))?;
            b.builtins.push((f.clone(), action));
            Ok(f)
        })?,
    )?;
    Ok(())
}

fn register_settings(lua: &Lua, api: &Table) -> Result<()> {
    api.set(
        "layout",
        lua.create_function(|lua, table: Table| {
            let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
            let scrolling = table
                .clone()
                .pairs::<String, Value>()
                .any(|p| p.is_ok_and(|(k, _)| k != "border"));
            layout(&mut builder.config, table)?;
            builder.scrolling_layout |= scrolling;
            Ok(())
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
    api.set("touchpad", lua.create_function(touchpad)?)?;
    api.set("autostart", lua.create_function(autostart)?)?;
    api.set("idle", lua.create_function(idle)?)?;
    api.set("lock_screen", lua.create_function(lock_screen)?)?;
    api.set(
        "lid",
        lua.create_function(|lua, on: Value| {
            let Value::Boolean(on) = on else {
                return Err(Error::runtime("lid must be true or false"));
            };
            update_programs(lua, |config| config.idle.lid = on)
        })?,
    )?;
    api.set(
        "x11",
        lua.create_function(|lua, on: Value| {
            let Value::Boolean(on) = on else {
                return Err(Error::runtime("x11 must be true or false"));
            };
            let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
            builder.config.x11 = on;
            Ok(())
        })?,
    )?;
    api.set("on_idle", lua.create_function(on_idle)?)?;
    api.set("swipe", lua.create_function(swipe)?)?;
    api.set("output", lua.create_function(output)?)?;
    api.set(
        "bind",
        lua.create_function(
            |lua, (spec, action, options): (String, Value, Option<Table>)| {
                let key = Key::parse(&spec).map_err(Error::runtime)?;
                let (action, press) = (target(action)?, press(options)?);
                lua.app_data_mut::<Builder>()
                    .ok_or_else(load_only)?
                    .bind(key, action, press)
            },
        )?,
    )?;
    api.set(
        "unbind",
        lua.create_function(|lua, spec: String| {
            let key = Key::parse(&spec).map_err(Error::runtime)?;
            lua.app_data_mut::<Builder>()
                .ok_or_else(load_only)?
                .unbind(key)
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
    if !(1..=MAX_PRESETS).contains(&len) {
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
    Ok(widths)
}

// Config and generated editor types share the legacy pixel alias.
pub(super) const COLUMN_WIDTH: &str = "default_column_width";
pub(super) const COLUMN_PIXELS: &str = "column_width_px";

fn layout(config: &mut Config, table: Table) -> Result<()> {
    let mut fields = Vec::new();
    let mut border = config.layout.border;
    for pair in table.pairs::<String, Value>() {
        let (mut name, value) = pair?;
        let field = match name.as_str() {
            "border" => {
                match value {
                    Value::Integer(n) if (0..=256).contains(&n) => border = n as i32,
                    _ => {
                        return Err(Error::runtime(
                            "layout.border must be an integer in 0..=256",
                        ));
                    }
                }
                continue;
            }
            "column_widths" => Setting::Ratios(column_widths(value)?),
            COLUMN_WIDTH | COLUMN_PIXELS => {
                let width = size(&name, value)?;
                name = COLUMN_WIDTH.into();
                Setting::Size(width)
            }
            "gaps" | "margin" | "center_focused_column" => match value {
                Value::Boolean(b) => Setting::Boolean(b),
                Value::Integer(n) => Setting::Integer(n),
                _ => {
                    return Err(Error::runtime(format!(
                        "scrolling.{name} expected an integer or boolean"
                    )));
                }
            },
            _ => {
                return Err(Error::runtime(format!(
                    "scrolling.{name} unknown layout option"
                )));
            }
        };
        fields.push((name, field));
    }
    let settings = config.scrolling().edited(&fields).map_err(Error::runtime)?;
    config.layout = settings.layout;
    config.layout.border = border;
    config.column_widths = settings.column_widths;
    Ok(())
}

fn appearance(lua: &Lua, table: Table) -> Result<()> {
    let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
    for key in ["blur", "rounded_corners", "shadows", "shadow"] {
        // A raw read, since a metatable could call back into this builder.
        if table.raw_get::<Value>(key)? != Value::Nil {
            return Err(Error::runtime(format!(
                "appearance.{key} unsupported on River"
            )));
        }
    }
    let mut focused = builder.config.focused_border;
    let mut inactive = builder.config.inactive_border;
    let mut title_bars = builder.config.title_bars;
    let mut corner_radius = builder.config.corner_radius;
    let mut shadow_size = builder.config.shadow_size;
    let mut blur_size = builder.config.blur_size;
    let mut opacity = [
        builder.config.focused_opacity,
        builder.config.inactive_opacity,
        builder.config.shadow_opacity,
    ];
    for pair in table.pairs::<String, Value>() {
        let (field, value) = pair?;
        if field == "title_bars" {
            title_bars = value
                .as_boolean()
                .ok_or_else(|| Error::runtime("appearance.title_bars must be true or false"))?;
            continue;
        }
        if let Some(index) = ["focused_opacity", "inactive_opacity", "shadow_opacity"]
            .iter()
            .position(|name| *name == field)
        {
            opacity[index] = value
                .as_number()
                .or_else(|| value.as_integer().map(|v| v as f64))
                .filter(|v| (0.1..=1.).contains(v))
                .map(|v| (v * 1000.).round() as u16)
                .ok_or_else(|| {
                    Error::runtime(format!("appearance.{field} must be from 0.1 to 1"))
                })?;
            continue;
        }
        let length = match field.as_str() {
            "corner_radius" => Some(&mut corner_radius),
            "shadow_size" => Some(&mut shadow_size),
            "blur_size" => Some(&mut blur_size),
            _ => None,
        };
        if let Some(length) = length {
            *length = value
                .as_integer()
                .and_then(|v| u8::try_from(v).ok())
                .filter(|v| *v <= 64)
                .ok_or_else(|| {
                    Error::runtime(format!(
                        "appearance.{field} must be a whole number from 0 to 64"
                    ))
                })?;
            continue;
        }
        let color = value
            .as_string()
            .and_then(|s| Some(s.to_str().ok()?.to_owned()));
        let rgb = color
            .as_deref()
            .unwrap_or_default()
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
    builder.config.title_bars = title_bars;
    builder.config.corner_radius = corner_radius;
    builder.config.shadow_size = shadow_size;
    builder.config.blur_size = blur_size;
    [
        builder.config.focused_opacity,
        builder.config.inactive_opacity,
        builder.config.shadow_opacity,
    ] = opacity;
    Ok(())
}

fn keyboard(lua: &Lua, table: Table) -> Result<()> {
    use std::time::Duration;
    let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
    let mut repeat = builder.config.repeat;
    let mut settings = builder.config.keyboard.clone();
    for pair in table.pairs::<String, Value>() {
        let (field, value) = pair?;
        if settings.set(&field, &value).map_err(Error::runtime)? {
            continue;
        }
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
                    "invalid keyboard.{field} (expected layout, variant, model, options, typing_rate, typing_delay, repeat_rate 0..60 Hz or repeat_delay 100..5000 ms)"
                )));
            }
        }
    }
    builder.config.repeat = repeat;
    builder.config.keyboard = settings;
    Ok(())
}

fn touchpad(lua: &Lua, table: Table) -> Result<()> {
    let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
    let mut settings = builder.config.touchpad;
    for pair in table.pairs::<String, Value>() {
        let (field, value) = pair?;
        settings.set(&field, &value).map_err(Error::runtime)?;
    }
    builder.config.touchpad = settings;
    Ok(())
}

/// One program per call, written as in a binding.
fn autostart(lua: &Lua, args: Variadic<Value>) -> Result<()> {
    let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
    let argv = match <[Value; 1]>::try_from(Vec::from(args)) {
        Ok([Value::Table(list)]) => target(Value::Table(list))?,
        _ => return Err(Error::runtime("autostart expects one program as a list")),
    };
    if let Target::Program(argv) = argv {
        builder.config.autostart.push(argv);
    }
    if builder.config.program_bytes() > MAX_PROGRAM_BYTES {
        builder.config.autostart.pop();
        return Err(Error::runtime(
            "programs in bindings and autostart exceed 16 KiB in total. Put long commands in a script",
        ));
    }
    Ok(())
}

fn idle(lua: &Lua, table: Table) -> Result<()> {
    let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
    let mut settings = builder.config.idle.clone();
    for pair in table.pairs::<String, Value>() {
        let (field, value) = pair?;
        settings.set(&field, &value).map_err(Error::runtime)?;
    }
    builder.config.idle = settings;
    Ok(())
}

fn lock_screen(lua: &Lua, table: Table) -> Result<()> {
    let (mut program, mut before_sleep) = (None, None);
    for pair in table.pairs::<String, Value>() {
        let (field, value) = pair?;
        match (field.as_str(), value) {
            ("program", list @ Value::Table(_)) => {
                if let Target::Program(argv) = target(list)? {
                    program = Some(argv);
                }
            }
            ("program", _) => {
                return Err(Error::runtime("lock_screen.program expects a list"));
            }
            ("before_sleep", Value::Boolean(on)) => before_sleep = Some(on),
            ("before_sleep", _) => {
                return Err(Error::runtime(
                    "lock_screen.before_sleep must be true or false",
                ));
            }
            _ => {
                return Err(Error::runtime(format!(
                    "unknown lock_screen.{field} (expected program or before_sleep)"
                )));
            }
        }
    }
    if program.is_none() && before_sleep.is_none() {
        return Err(Error::runtime(
            "lock_screen expects program or before_sleep",
        ));
    }
    update_programs(lua, |config| {
        if let Some(argv) = program {
            config.idle.lock_program = argv;
        }
        if let Some(on) = before_sleep {
            config.idle.before_sleep = on;
        }
    })
}

fn on_idle(lua: &Lua, args: Variadic<Value>) -> Result<()> {
    let Ok([time, Value::Table(list)]) = <[Value; 2]>::try_from(Vec::from(args)) else {
        return Err(Error::runtime(
            "on_idle expects seconds and one program as a list",
        ));
    };
    let time = super::idle::seconds(&time)
        .ok_or_else(|| Error::runtime("on_idle expects 1..=86400 seconds"))?;
    if let Target::Program(argv) = target(Value::Table(list))? {
        update_programs(lua, |config| config.idle.programs.push((time, argv)))?;
    }
    Ok(())
}

/// Undo a change that makes the configuration too large to hand over.
fn update_programs(lua: &Lua, change: impl FnOnce(&mut Config)) -> Result<()> {
    let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
    let before = builder.config.idle.clone();
    change(&mut builder.config);
    if builder.config.program_bytes() > MAX_PROGRAM_BYTES || builder.config.idle.programs.len() > 32
    {
        builder.config.idle = before;
        return Err(Error::runtime(
            "too many idle programs, or all programs exceed 16 KiB in total. Put long commands in a script",
        ));
    }
    Ok(())
}

/// A swipe is one more trigger for the actions that a key accepts.
fn swipe(
    lua: &Lua,
    (fingers, direction, action, options): (Value, String, Value, Option<Table>),
) -> Result<()> {
    use wadi::layout::Direction;
    let Value::Integer(fingers @ 3..=5) = fingers else {
        return Err(Error::runtime("swipe expects 3 to 5 fingers"));
    };
    let direction = match direction.as_str() {
        "left" => Direction::Left,
        "right" => Direction::Right,
        "up" => Direction::Up,
        "down" => Direction::Down,
        _ => {
            return Err(Error::runtime(
                "swipe expects the direction left, right, up or down",
            ));
        }
    };
    let key = Key::swipe(fingers as u32, direction);
    let press = press(options)?;
    if press.locked {
        return Err(Error::runtime("a swipe cannot be locked = true"));
    }
    let action = match action {
        Value::Boolean(false) => None,
        action => Some(target(action)?),
    };
    let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
    match action {
        Some(action) => builder.bind(key, action, press),
        None => builder.unbind(key),
    }
}

fn output(lua: &Lua, (name, table): (String, Table)) -> Result<()> {
    let mut builder = lua.app_data_mut::<Builder>().ok_or_else(load_only)?;
    if name.is_empty() || name.len() > 64 || !name.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(Error::runtime(format!("invalid output name {name:?}")));
    }
    let mut scale = None;
    for pair in table.pairs::<String, Value>() {
        let (field, value) = pair?;
        let number = match value {
            Value::Integer(n) => n as f64,
            Value::Number(n) => n,
            _ => f64::NAN,
        };
        if field != "scale" || !(1. ..=4.).contains(&number) {
            return Err(Error::runtime(format!(
                "invalid output {name:?} setting {field} (expected scale 1..4)"
            )));
        }
        // Clients receive scales in this unit.
        scale = Some((number * 120.).round() as u32);
    }
    let scale = scale.ok_or_else(|| Error::runtime(format!("output {name:?} sets nothing")))?;
    builder.config.outputs.insert(name, scale);
    if builder.config.outputs.len() > 16 {
        return Err(Error::runtime("too many output settings"));
    }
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
