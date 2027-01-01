//! Shared policy execution. The host owns bindings and live protocol facts.
//! The selected engine sees only semantic actions and ordered changes.
mod ipc;
mod restore;
mod wire;

use crate::{
    active::{self, Active},
    config::policy::Trouble,
    config::{
        Choice, Config, Event as Notification, Fault, Idle, Keyboard, Setup, Touchpad, Tried,
        WindowInfo,
    },
    input::{Action, Key},
};
pub use restore::Restart;
use restore::{Checkpoint, Restarts, State};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use wadi::layout::motion::{Animation, Easing};
use wadi_engine::{
    Abilities, Accepted, Change, DragKind, Event, Inventory, Live, OutputId, Slot, WindowId,
};
use wire::Snapshot;

#[derive(Clone, Debug)]
pub enum Input {
    /// It can ask to open maximized.
    Open(wadi_engine::Window, Box<WindowInfo>, bool),
    Change(Change),
    Focus(WindowId),
    Reveal(WindowId),
    Maximize(WindowId, bool),
    Minimize(WindowId),
    /// A bar chose a workspace.
    Workspace(OutputId, u32),
    Binding(u64),
    /// A file of the configuration was saved.
    Saved,
    BeginDrag {
        sample: Slot,
        moving: bool,
        kind: DragKind,
        grip: (i32, i32),
    },
    Drag {
        id: WindowId,
        delta: (i32, i32),
    },
    EndDrag(WindowId),
}

/// Programs reach the host with the configuration, so starting one needs
/// neither the worker nor Lua.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Shortcut {
    Close,
    Stop,
    Lock,
    DisplaysOff,
    Program(Vec<String>),
    Policy(u64),
}

/// Something a Lua callback asks that has nothing to do with the layout.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Ask {
    Lock,
    DisplaysOff,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Binding {
    pub shortcut: Shortcut,
    pub repeating: bool,
    pub locked: bool,
}

/// Repeats per second for `repeating` bindings without a `repeat_rate`.
const DEFAULT_RATE: u32 = 25;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Chord(u32, bool, bool, bool, bool);
impl From<Key> for Chord {
    fn from(k: Key) -> Self {
        Self(k.symbol, k.logo, k.shift, k.alt, k.ctrl)
    }
}
impl From<Chord> for Key {
    fn from(c: Chord) -> Self {
        Self {
            symbol: c.0,
            logo: c.1,
            shift: c.2,
            alt: c.3,
            ctrl: c.4,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Profile {
    motion: Option<(std::time::Duration, bool)>,
    colors: [[u8; 3]; 2],
    corner_radius: u8,
    opacity: [u16; 2],
    shadow: (u8, u16),
    blur: u8,
    /// To maximize and to minimize.
    abilities: (bool, bool),
    keys: Vec<(Chord, Binding)>,
    /// Delay and interval of held shortcuts.
    repeat: (std::time::Duration, std::time::Duration),
    move_window: Option<Chord>,
    resize: Option<Chord>,
    // None keeps what the host uses, so recovery cannot change the layout.
    keyboard: Option<Keyboard>,
    touchpad: Option<Touchpad>,
    title_bars: Option<bool>,
    x11: Option<bool>,
    outputs: Option<BTreeMap<String, u32>>,
    autostart: Option<Vec<Vec<String>>>,
    idle: Option<Idle>,
    /// For a replacement of this process.
    setup: Option<Setup>,
}

/// Bytes of program names and arguments that one transaction may request.
const LAUNCH_LIMIT: usize = 16 * 1024;

/// What the host has to know about a load.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Report {
    /// Files to watch, none if saving should not reload.
    /// Bytes, since a path need not be text.
    files: Vec<Vec<u8>>,
    /// The configuration in use is an older one or the defaults.
    pub fault: Option<Fault>,
    /// The defaults are in use, since nothing else worked yet.
    pub defaults: bool,
}

/// Bytes of paths in one report, far above any real configuration. All of a
/// report has to fit into one message.
const PATHS_LIMIT: usize = 16 * 1024;

impl Report {
    fn new(tried: &Tried, fault: Option<Fault>, config: &Config) -> Self {
        let auto = config.auto_reload;
        let shared = crate::config::shared_dirs();
        let mut left = PATHS_LIMIT;
        // An update of a package should not reload anything.
        let files = tried
            .paths()
            .filter(|path| auto && !shared.iter().any(|dir| path.starts_with(dir)))
            .filter_map(|path| std::path::absolute(path).ok())
            .take_while(|path| {
                let size = path.as_os_str().len() + 8;
                let fits = size <= left;
                left = left.saturating_sub(size);
                fits
            })
            .map(|path| path.into_os_string().into_vec())
            .collect();
        // Every configuration from files has them on record.
        let defaults = fault.is_some() && config.tried.paths().next().is_none();
        Self {
            files,
            fault,
            defaults,
        }
    }

    pub fn paths(&mut self) -> Vec<PathBuf> {
        let files = std::mem::take(&mut self.files).into_iter();
        files.map(|path| OsString::from_vec(path).into()).collect()
    }
}

struct Runner {
    active: Active,
    config: Config,
    path: Option<PathBuf>,
    actions: BTreeMap<u64, Action>,
    ids: BTreeMap<Key, u64>,
    next: u64,
    metadata: BTreeMap<WindowId, WindowInfo>,
    profile: Option<Profile>,
    reload: bool,
    /// A file changed. Whether its content did is still open.
    saved: bool,
    /// What the last load read, also if it failed. None for the defaults.
    tried: Option<Tried>,
    report: Option<Report>,
    switch: Option<String>,
    /// The setup of a switch that failed, for the next save.
    retry: Option<String>,
    trouble: Trouble,
    stop: bool,
    drag: Option<WindowId>,
    // The host starts these. No engine process ever launches a program.
    launches: Vec<Vec<String>>,
    asks: Vec<Ask>,
    // Windows to toggle. Only the host knows which ones are fullscreen.
    fullscreen: Vec<WindowId>,
    state: State,
    // The last reported state and a buffer for the next one.
    reported: Option<Vec<u8>>,
    scratch: Vec<u8>,
}
fn trouble(config: &Config) -> Trouble {
    let policy = config.lua.as_ref();
    policy.map(|lua| lua.0.trouble()).unwrap_or_default()
}

impl Runner {
    fn open(
        path: Option<&Path>,
        defaults: bool,
        setup: Option<&Setup>,
    ) -> Result<(Self, Profile), String> {
        let loaded = if defaults {
            None
        } else {
            Some(Config::load_setup(path, setup.map(Choice::from).as_ref()))
        };
        // A mistake must not keep anyone out of the session.
        let (config, fault) = match loaded {
            None => (None, None),
            Some(Ok(config)) => (Some(config), None),
            Some(Err(fault)) => {
                diagnostic!("wadi-nested: using the defaults: {fault}");
                (None, Some(fault))
            }
        };
        let own = config.is_some();
        let (mut runner, mut profile) = Self::new(config.unwrap_or_default(), path);
        // Never in place of the defaults, which have to work when nothing else does.
        #[cfg(feature = "nested-fixture")]
        if own && let Some(canvas) = Active::canvas(&runner.config) {
            runner.active = canvas;
            runner.config.abilities = Abilities::default();
            profile = runner.bindings();
        }
        if let Some(fault) = fault {
            runner.failed(fault);
        } else if own {
            runner.loaded();
        }
        if !own {
            profile.keyboard = None;
            profile.touchpad = None;
            profile.title_bars = None;
            profile.x11 = None;
            profile.outputs = None;
            profile.autostart = None;
            profile.idle = None;
        }
        Ok((runner, profile))
    }

    fn new(mut config: Config, path: Option<&Path>) -> (Self, Profile) {
        let trouble = trouble(&config);
        let active = Active::new(&mut config);
        let mut runner = Self {
            active,
            config,
            path: path.map(Path::to_owned),
            actions: BTreeMap::new(),
            ids: BTreeMap::new(),
            next: 0,
            metadata: BTreeMap::new(),
            profile: None,
            reload: false,
            saved: false,
            tried: None,
            report: None,
            switch: None,
            retry: None,
            trouble,
            stop: false,
            drag: None,
            launches: Vec::new(),
            asks: Vec::new(),
            fullscreen: Vec::new(),
            state: State::Same,
            reported: None,
            scratch: Vec::new(),
        };
        let profile = runner.bindings();
        (runner, profile)
    }

    fn bindings(&mut self) -> Profile {
        let mut actions = BTreeMap::new();
        let mut ids = BTreeMap::new();
        let mut keys = Vec::new();
        for (&key, action) in &self.config.keys {
            let shortcut = match action {
                Action::Close => Shortcut::Close,
                Action::Stop => Shortcut::Stop,
                Action::Lock => Shortcut::Lock,
                Action::DisplaysOff => Shortcut::DisplaysOff,
                Action::Spawn(argv) => Shortcut::Program(argv.clone()),
                _ => {
                    // Keep compatible typed commands across a swap. VM-local
                    // indices never identify an action in a different script.
                    let id = self
                        .ids
                        .get(&key)
                        .copied()
                        .filter(|id| {
                            !matches!(action, Action::Callback(_) | Action::Lua(_))
                                && self.actions.get(id) == Some(action)
                        })
                        .unwrap_or_else(|| {
                            self.next += 1;
                            self.next
                        });
                    actions.insert(id, action.clone());
                    ids.insert(key, id);
                    Shortcut::Policy(id)
                }
            };
            let press = self.config.presses.get(&key).copied().unwrap_or_default();
            let direct = self.config.repeat.interval.is_some() && action.repeatable();
            let binding = Binding {
                shortcut,
                repeating: press.repeating || direct,
                locked: press.locked,
            };
            keys.push((key.into(), binding));
        }
        self.actions = actions;
        self.ids = ids;
        let can = self.config.abilities;
        Profile {
            motion: self.config.animation.enabled.then_some((
                self.config.animation.duration,
                self.config.animation.easing == Easing::Linear,
            )),
            keys,
            repeat: (
                self.config.repeat.delay,
                self.config
                    .repeat
                    .interval
                    .unwrap_or(std::time::Duration::from_secs(1) / DEFAULT_RATE),
            ),
            colors: [self.config.inactive_border, self.config.focused_border],
            corner_radius: self.config.corner_radius,
            opacity: [self.config.inactive_opacity, self.config.focused_opacity],
            shadow: (self.config.shadow_size, self.config.shadow_opacity),
            blur: self.config.blur_size,
            abilities: (can.maximize, can.minimize),
            move_window: self.config.mouse.move_window.map(Into::into),
            resize: self.config.mouse.resize.map(Into::into),
            keyboard: Some(self.config.keyboard.clone()),
            touchpad: Some(self.config.touchpad),
            title_bars: Some(self.config.title_bars),
            x11: Some(self.config.x11),
            outputs: Some(self.config.outputs.clone()),
            autostart: Some(self.config.autostart.clone()),
            idle: Some(self.config.idle.clone()),
            setup: self.config.setup.clone(),
        }
    }

    fn loaded(&mut self) {
        let tried = self.config.tried.clone();
        self.report = Some(Report::new(&tried, None, &self.config));
        self.tried = Some(tried);
    }

    fn failed(&mut self, mut fault: Fault) {
        let tried = std::mem::take(&mut fault.tried);
        self.report = Some(Report::new(&tried, Some(fault), &self.config));
        self.tried = Some(tried);
    }

    fn replace(&mut self) -> Result<(), Fault> {
        let switch = self.switch.take();
        self.retry.clone_from(&switch);
        let next = self.config.next(self.path.as_deref(), switch)?;
        let tried = next.tried.clone();
        let trouble = trouble(&next);
        // Active validates a trial against all live objects and swaps only
        // after its first decision succeeds. A failed trial retains both VMs.
        self.active.reload(&mut self.config, next).map_err(|e| {
            let fault = trouble.take(&tried);
            let fault = fault.unwrap_or_else(|| Fault::new(format!("{e:?}")));
            Fault { tried, ..fault }
        })?;
        self.trouble = trouble;
        self.retry = None;
        self.profile = Some(self.bindings());
        self.loaded();
        Ok(())
    }
    fn action(&mut self, action: Action) -> Result<(), String> {
        let event = match action {
            Action::Navigate(d) => Event::Navigate(d),
            Action::Focus(id) => Event::Reveal(id),
            Action::Scroll(c) => Event::Command(active::Action::Scroll(c)),
            Action::Float(c) => Event::Command(active::Action::Float(c)),
            Action::Lua(i) => Event::Command(active::Action::Lua(i)),
            Action::Callback(i) => {
                match self.config.callback(i) {
                    Ok(actions) => {
                        for action in actions {
                            self.action(action)?;
                            if self.stop {
                                break;
                            }
                        }
                    }
                    Err(e) => diagnostic!("wadi-nested: callback failed: {e}"),
                }
                return Ok(());
            }
            Action::Reload => {
                self.reload = true;
                return Ok(());
            }
            Action::Setup(name) => {
                self.reload = true;
                self.switch = Some(name);
                return Ok(());
            }
            Action::Stop => {
                self.stop = true;
                return Ok(());
            }
            Action::Lock => {
                self.asks.push(Ask::Lock);
                return Ok(());
            }
            Action::DisplaysOff => {
                self.asks.push(Ask::DisplaysOff);
                return Ok(());
            }
            Action::Fullscreen => {
                // What came before it in this batch can still move the focus.
                let decision = self.active.finish().map_err(|e| format!("{e:?}"))?;
                self.fullscreen.extend(decision.focus());
                return Ok(());
            }
            Action::Spawn(argv) => {
                let size = |argv: &[String]| argv.iter().map(|a| a.len() + 8).sum::<usize>();
                let queued: usize = self.launches.iter().map(|argv| size(argv)).sum();
                if queued + size(&argv) > LAUNCH_LIMIT {
                    diagnostic!("wadi-nested: skipped {:?}, command too long", argv.first());
                } else {
                    self.launches.push(argv);
                }
                return Ok(());
            }
            _ => return Ok(()),
        };
        self.active.push(event).map_err(|e| format!("{e:?}"))?;
        Ok(())
    }
    fn apply(&mut self, batch: &[Input]) -> Result<&Accepted, String> {
        let result = self.run(batch);
        self.explain(result)?;
        Ok(self.active.accepted())
    }

    /// An error inside a plugin says more than the failure it leads to.
    fn explain(&mut self, result: Result<(), String>) -> Result<(), String> {
        if result.is_err()
            && let Some(fault) = self.trouble.take(&self.config.tried)
        {
            // The defaults follow if a new start does not help.
            self.report = Some(Report {
                defaults: true,
                ..Report::new(&self.config.tried, Some(fault), &self.config)
            });
        }
        result
    }

    fn run(&mut self, batch: &[Input]) -> Result<(), String> {
        let old_focus = self.active.accepted().focus();
        for input in batch.iter().cloned() {
            let event = match input {
                Input::Open(w, info, maximized) => {
                    let placement = self.config.placement(&info);
                    self.config.observe(Notification::Open, Some((w.id, &info)));
                    self.metadata.insert(w.id, *info);
                    let open = Event::OpenWith(w, placement);
                    if !maximized {
                        open
                    } else {
                        self.active.push(open).map_err(|e| format!("{e:?}"))?;
                        Event::Maximize(w.id, true)
                    }
                }
                Input::Change(c) => {
                    if let Change::Update(window) = c
                        && let Some(info) = self.metadata.get_mut(&window.id)
                    {
                        info.parent = window.parent;
                    }
                    if let Change::Close(id) = c
                        && let Some(info) = self.metadata.remove(&id)
                    {
                        self.config.observe(Notification::Close, Some((id, &info)));
                    }
                    Event::Change(c)
                }
                Input::Saved => {
                    self.saved = true;
                    continue;
                }
                Input::Focus(id) => Event::Focus(id),
                Input::Reveal(id) => Event::Reveal(id),
                Input::Maximize(id, on) => Event::Maximize(id, on),
                Input::Minimize(id) => Event::Minimize(id),
                Input::Workspace(output, number) => Event::Workspace(output, number),
                Input::Binding(i) => {
                    if let Some(action) = self.actions.get(&i).cloned() {
                        self.action(action)?;
                    }
                    continue;
                }
                Input::BeginDrag {
                    sample,
                    moving,
                    kind,
                    grip,
                } => {
                    self.drag = Some(sample.id);
                    Event::BeginDrag {
                        sample,
                        moving,
                        kind,
                        grip,
                    }
                }
                Input::Drag { id, delta } => Event::Drag { id, delta },
                Input::EndDrag(id) => {
                    self.drag = None;
                    Event::EndDrag(id)
                }
            };
            self.active.push(event).map_err(|e| format!("{e:?}"))?;
        }
        self.active.finish().map_err(|e| format!("{e:?}"))?;
        if std::mem::take(&mut self.saved) && !self.tried.as_ref().is_some_and(Tried::unchanged) {
            self.reload = true;
            self.switch = self.switch.take().or(self.retry.take());
        }
        if std::mem::take(&mut self.reload) && !self.stop {
            if let Err(error) = self.replace() {
                diagnostic!("wadi-nested: keeping previous configuration: {error}");
                self.failed(error);
            } else {
                diagnostic!(
                    "wadi-nested: configuration reloaded{}",
                    self.config.setup_note()
                );
            }
        }
        let focus = self.active.accepted().focus();
        if focus != old_focus || self.profile.is_some() {
            self.config.observe(
                Notification::Focus,
                focus.and_then(|id| self.metadata.get(&id).map(|i| (id, i))),
            );
        }
        self.config.dispatch_observers(true);
        // A window that just opened can have the focus now. The host accepts no
        // grab of another one.
        self.drag = self
            .drag
            .filter(|&id| focus == Some(id) && self.active.dragging(id));
        self.report_state();
        Ok(())
    }
}

pub use ipc::serve;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    os::unix::{ffi::OsStringExt, net::UnixDatagram},
    path::Path,
    process::Child,
};

enum Backend {
    Embedded(Box<Runner>),
    Ipc(ipc::Worker),
    Stopped,
}

pub struct Manager {
    #[cfg(feature = "nested-fixture")]
    pub calls: [u64; 3],
    backend: Backend,
    path: Option<PathBuf>,
    /// The setup in use. The defaults forget a switch, since it may be why
    /// they became necessary.
    setup: Option<Setup>,
    pending_profile: Option<Profile>,
    pub animation: Animation,
    pub colors: [[u8; 3]; 2],
    pub corner_radius: u8,
    /// Without and with focus, as the colors, in thousandths.
    pub opacity: [u16; 2],
    /// How far it reaches in logical pixels, and its opacity in thousandths.
    pub shadow: (u8, u16),
    /// How far it spreads colors in logical pixels.
    pub blur: u8,
    /// Of the window manager in use.
    pub abilities: Abilities,
    pub stop_requested: bool,
    pub completed: Option<(u64, bool)>,
    /// About the last load, until the host takes it.
    pub report: Option<Report>,
    inventory: Inventory,
    checkpoint: Checkpoint,
    restarts: Restarts,
    pub keys: BTreeMap<Key, Binding>,
    pub repeat: (std::time::Duration, std::time::Duration),
    pub keyboard: Option<Keyboard>,
    pub touchpad: Option<Touchpad>,
    pub title_bars: Option<bool>,
    pub x11: Option<bool>,
    pub autostart: Option<Vec<Vec<String>>>,
    pub idle: Option<Idle>,
    configured: bool,
    pub outputs: Option<BTreeMap<String, u32>>,
    pub launches: Vec<Vec<String>>,
    pub asks: Vec<Ask>,
    pub fullscreen: Vec<WindowId>,
    pub move_window: Option<Key>,
    pub resize: Option<Key>,
    drag: Option<WindowId>,
}

/// Take over what the runner decided.
fn adopt(inventory: &mut Inventory, d: &Accepted) -> Result<(), String> {
    let (stack, spaces) = (Some(d.stack()), d.groups());
    inventory
        .publish(d.targets(), stack, d.active(), d.focus(), spaces)
        .map(|_| ())
        .map_err(|e| format!("{e:?}"))
}

impl Manager {
    pub fn new(embedded: bool, path: Option<&Path>) -> crate::Result<Self> {
        let mut manager = Self {
            #[cfg(feature = "nested-fixture")]
            calls: [0; 3],
            backend: Backend::Stopped,
            path: path.map(Path::to_owned),
            setup: None,
            animation: Animation::default(),
            colors: [[64; 3], [112, 202, 192]],
            corner_radius: 0,
            opacity: [1000; 2],
            shadow: (0, 0),
            blur: 0,
            abilities: Abilities::default(),
            pending_profile: None,
            completed: None,
            report: None,
            stop_requested: false,
            inventory: Inventory::default(),
            checkpoint: Checkpoint::default(),
            restarts: Restarts::default(),
            keys: BTreeMap::new(),
            repeat: Default::default(),
            keyboard: None,
            touchpad: None,
            title_bars: None,
            x11: None,
            outputs: None,
            autostart: None,
            idle: None,
            configured: false,
            launches: Vec::new(),
            asks: Vec::new(),
            fullscreen: Vec::new(),
            move_window: None,
            resize: None,
            drag: None,
        };
        manager.start(embedded, path, false)?;
        Ok(manager)
    }
    fn install(&mut self, profile: Profile) {
        self.animation = profile
            .motion
            .map(|(duration, linear)| Animation {
                enabled: true,
                duration,
                easing: if linear {
                    Easing::Linear
                } else {
                    Easing::EaseOutCubic
                },
            })
            .unwrap_or_default();
        self.colors = profile.colors;
        self.corner_radius = profile.corner_radius;
        self.opacity = profile.opacity;
        self.shadow = profile.shadow;
        self.blur = profile.blur;
        let (maximize, minimize) = profile.abilities;
        self.abilities = Abilities { maximize, minimize };
        self.setup = profile.setup;
        // Only the defaults leave the host's settings alone. A reload
        // returns from them to the user's configuration.
        self.restarts.defaults = profile.outputs.is_none();
        if profile.keyboard.is_some() {
            self.keyboard = profile.keyboard;
        }
        if profile.touchpad.is_some() {
            self.touchpad = profile.touchpad;
        }
        if profile.title_bars.is_some() {
            self.title_bars = profile.title_bars;
        }
        if profile.x11.is_some() {
            self.x11 = profile.x11;
        } else if !self.configured {
            self.x11 = Some(true);
        }
        if profile.outputs.is_some() {
            self.outputs = profile.outputs;
        }
        if profile.idle.is_some() {
            self.idle = profile.idle;
            self.configured = true;
        } else if !std::mem::replace(&mut self.configured, true) {
            // The configuration never worked. Locking still has to.
            self.idle = Some(Idle::default());
        }
        if profile.autostart.is_some() {
            self.autostart = profile.autostart;
        }
        self.keys = profile
            .keys
            .into_iter()
            .map(|(k, v)| (k.into(), v))
            .collect();
        self.repeat = profile.repeat;
        self.move_window = profile.move_window.map(Into::into);
        self.resize = profile.resize.map(Into::into);
    }
    fn start(&mut self, embedded: bool, path: Option<&Path>, defaults: bool) -> crate::Result<()> {
        if embedded {
            let (mut runner, profile) = Runner::open(path, defaults, self.setup.as_ref())?;
            self.install(profile);
            self.report = runner.report.take();
            self.backend = Backend::Embedded(Box::new(runner));
        } else {
            self.backend = Backend::Ipc(ipc::Worker::start(path, defaults, self.setup.as_ref())?);
        }
        Ok(())
    }
    pub fn live(&self) -> &Live {
        self.inventory.live()
    }
    pub fn accepted(&self) -> &Accepted {
        self.inventory.accepted()
    }
    pub fn socket(&self) -> Option<&UnixDatagram> {
        if let Backend::Ipc(w) = &self.backend {
            Some(w.socket())
        } else {
            None
        }
    }
    #[cfg(feature = "nested-fixture")]
    pub fn status(&self) -> (u64, usize, bool) {
        match &self.backend {
            Backend::Ipc(w) => w.status(),
            _ => (0, 0, false),
        }
    }
    pub fn fence(&self) -> Option<u64> {
        match &self.backend {
            Backend::Ipc(worker) => worker.fence(),
            _ => None,
        }
    }
    pub fn timeout(&self) -> Option<std::time::Duration> {
        match &self.backend {
            Backend::Ipc(w) => w.remaining(),
            _ => None,
        }
    }
    pub fn overdue(&self) -> bool {
        matches!(&self.backend, Backend::Ipc(w) if w.overdue())
    }
    pub fn busy(&self) -> bool {
        matches!(&self.backend, Backend::Ipc(w) if w.busy())
    }
    pub fn dragging(&self, id: WindowId) -> bool {
        self.busy() || self.drag == Some(id)
    }
    pub fn stop(&mut self) -> Option<Child> {
        self.drag = None;
        self.keys.clear();
        self.move_window = None;
        self.resize = None;
        self.completed = None;
        self.pending_profile = None;
        self.checkpoint.abandon();
        self.stop_requested = false;
        if let Backend::Ipc(mut w) = std::mem::replace(&mut self.backend, Backend::Stopped) {
            w.terminate()
        } else {
            None
        }
    }
    pub fn dispatch(&mut self, event: Input) -> Result<bool, String> {
        let change = match &event {
            Input::Change(c) => Some(*c),
            Input::Open(w, ..) => Some(Change::Open(*w)),
            _ => None,
        };
        if let Some(change) = change {
            self.checkpoint.record(&self.inventory, &event);
            self.inventory.apply(change).map_err(|e| format!("{e:?}"))?;
        }
        match &mut self.backend {
            Backend::Ipc(w) => {
                w.submit(event)?;
                Ok(false)
            }
            Backend::Embedded(runner) => {
                let result = runner.apply(&[event]).map(|_| ());
                self.launches.append(&mut runner.launches);
                if runner.report.is_some() {
                    self.report = runner.report.take();
                }
                self.asks.append(&mut runner.asks);
                self.fullscreen.append(&mut runner.fullscreen);
                result?;
                self.checkpoint.report(std::mem::take(&mut runner.state));
                let d = runner.active.accepted();
                adopt(&mut self.inventory, d)?;
                self.checkpoint.accept();
                self.drag = runner.drag;
                self.stop_requested = runner.stop;
                #[cfg(feature = "nested-fixture")]
                {
                    self.calls = crate::fixture::calls();
                }
                if let Some(profile) = runner.profile.take() {
                    self.install(profile);
                }
                Ok(true)
            }
            Backend::Stopped => Ok(false),
        }
    }
    pub fn receive(&mut self) -> Result<bool, String> {
        let Backend::Ipc(w) = &mut self.backend else {
            return Ok(false);
        };
        let Some((reply, obsolete)) = w.receive()? else {
            return Ok(false);
        };
        #[cfg(feature = "nested-fixture")]
        {
            self.calls = reply.calls;
        }
        if let Some(profile) = reply.profile {
            // The worker already runs it. Its replacement must as well, even
            // if this one fails before the rest is installed.
            self.setup.clone_from(&profile.setup);
            self.pending_profile = Some(profile);
        }
        self.stop_requested = reply.stop;
        // Independent of the layout, so an obsolete reply still launches.
        self.launches.extend(reply.launches);
        if reply.report.is_some() {
            self.report = reply.report;
        }
        self.asks.extend(reply.asks);
        self.fullscreen
            .extend(reply.fullscreen.into_iter().map(WindowId));
        let snapshot = reply.result?;
        self.checkpoint.report(reply.state);
        self.completed = Some((reply.stamp.sequence, obsolete));
        if obsolete {
            return Ok(false);
        }
        let drag = snapshot.drag.map(WindowId);
        snapshot.publish(&mut self.inventory)?;
        self.checkpoint.accept();
        self.drag = drag;
        if let Some(profile) = self.pending_profile.take() {
            self.install(profile);
        }
        Ok(true)
    }
    /// What to try after a failure. None once restarting has not helped.
    pub fn after_failure(&mut self) -> Option<Restart> {
        self.restarts.next(std::time::Instant::now())
    }
    /// Not the defaults, whatever failed before.
    pub fn try_configuration(&mut self) {
        self.restarts = Restarts::default();
    }
    /// The next start reads the user's files. What failed before still counts.
    pub fn leave_defaults(&mut self) {
        self.restarts.defaults = false;
    }
    pub fn recovery_requested(&mut self) {
        self.restarts.requested(std::time::Instant::now());
    }
    pub fn recover(&mut self, embedded: bool, restart: Restart) -> crate::Result<bool> {
        let path = self.path.clone();
        let defaults = restart == Restart::Defaults || self.restarts.defaults;
        if restart == Restart::Defaults {
            self.checkpoint.forget();
        }
        // Remember the choice even if this attempt never replies.
        self.restarts.defaults = defaults;
        self.start(embedded, path.as_deref(), defaults)?;
        let (restore, batch) = self.checkpoint.restore(&self.inventory)?;
        match &mut self.backend {
            Backend::Ipc(w) => {
                w.restore(restore, &batch)?;
                Ok(false)
            }
            Backend::Embedded(runner) => {
                let result = runner
                    .resume(restore, defaults)
                    .and_then(|()| runner.apply(&batch).map(|_| ()));
                if runner.report.is_some() {
                    self.report = runner.report.take();
                }
                result?;
                self.checkpoint.report(std::mem::take(&mut runner.state));
                let d = runner.active.accepted();
                adopt(&mut self.inventory, d)?;
                self.checkpoint.accept();
                if let Some(profile) = runner.profile.take() {
                    self.install(profile);
                }
                Ok(true)
            }
            Backend::Stopped => Err("manager unavailable".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn embedded_and_recovered_managers_have_no_transport() {
        let mut manager =
            Manager::new(true, Some(Path::new("examples/floating-rust.lua"))).unwrap();
        assert!(manager.socket().is_none());
        assert!(manager.stop().is_none());
        assert!(manager.recover(true, Restart::Defaults).unwrap());
        assert!(manager.socket().is_none());
        assert!(matches!(manager.backend, Backend::Embedded(_)));
    }

    #[test]
    fn locking_survives_a_configuration_that_never_worked() {
        let mut manager =
            Manager::new(true, Some(Path::new("examples/floating-rust.lua"))).unwrap();
        assert!(manager.idle.take().is_some());
        // After a crash, the settings of the host stay as they are.
        assert!(manager.recover(true, Restart::Defaults).unwrap());
        assert!(manager.idle.is_none());
        // Before any configuration worked, there are none to keep.
        manager.configured = false;
        assert!(manager.recover(true, Restart::Defaults).unwrap());
        assert_eq!(manager.idle, Some(Idle::default()));
    }
}
