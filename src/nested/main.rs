//! Private, single-output Wayland development host.
//! Protocol plumbing adapted from Smithay's minimal example (see LICENSE.smithay).
macro_rules! diagnostic {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr().lock(), $($arg)*);
    }};
}

// Trace only the private fixture, with one monotonic origin per replay.
macro_rules! trace_frame {
    ($host:ident, $($arg:tt)*) => {
        #[cfg(feature = "nested-fixture")]
        if let Some(origin) = $host.counts.trace {
            diagnostic!("frame {} {}", origin.elapsed().as_micros(), format_args!($($arg)*));
        }
    };
}

// Only an explicitly enabled fixture records inclusive wall time.
// In ordinary builds the expression is evaluated without any clock access.
macro_rules! timed {
    ($host:ident, $field:ident, $work:expr) => {{
        #[cfg(feature = "nested-fixture")]
        let start = $host.counts.timing.enabled.then(std::time::Instant::now);
        let value = $work;
        #[cfg(feature = "nested-fixture")]
        if let Some(start) = start {
            $host.counts.timing.$field += start.elapsed();
        }
        value
    }};
}

// Reuse the existing configuration and policy adapters in both executables.
#[allow(dead_code)]
#[path = "../active.rs"]
mod active;
#[allow(dead_code, unused_imports)]
#[path = "../config/mod.rs"]
mod config;
#[path = "../../examples/floating_rust/mod.rs"]
mod floating_rust;
#[allow(dead_code)]
#[path = "../input.rs"]
mod input;

mod activation;
mod away;
mod blur;
mod capture;
mod clipboard;
mod cursor;
mod decoration;
mod dmabuf;
#[path = "../effects.rs"]
mod effects;
#[cfg(feature = "nested-fixture")]
mod fixture;
mod fullscreen;
mod gesture;
mod helper;
mod idle;
mod keyboard;
#[cfg(feature = "direct-input")]
#[path = "../direct/kms.rs"]
mod kms;
#[cfg(feature = "direct-input")]
#[path = "../direct/lab.rs"]
mod lab;
#[path = "../launch.rs"]
mod launch;
mod layer;
mod lid;
mod lock;
mod manager;
mod maximize;
mod outputs;
mod pacing;
mod panel;
mod pointer;
mod popup;
mod power;
mod protocol;
mod render;
mod scale;
mod watch;
mod windows;
mod wm;
mod workspaces;
mod x11;
#[path = "../xdg.rs"]
mod xdg;

use signal_hook::{
    consts::{SIGCHLD, SIGINT, SIGTERM},
    low_level::pipe,
};
use smithay::{
    backend::{
        renderer::gles::{GlesRenderbuffer, GlesRenderer},
        winit::{self, WinitEvent},
    },
    input::{
        SeatState,
        keyboard::{KeyboardHandle, Keycode},
    },
    reexports::{
        calloop::{EventLoop, Interest, Mode, PostAction, generic::Generic},
        wayland_server::{Display, ListeningSocket},
        winit::window::Window,
    },
    wayland::{compositor::CompositorState, shell::xdg::XdgShellState, shm::ShmState},
};
use std::{
    error::Error,
    fs::Permissions,
    os::{
        fd::AsFd,
        unix::{fs::PermissionsExt, net::UnixStream},
    },
    sync::Arc,
    time::Instant,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Management {
    Running,
    Replacing(wm::Restart),
    Stopped,
}

struct Host {
    watch: watch::Watch,
    panel: panel::Panel,
    /// The window manager kept failing. A user can also stop it.
    gave_up: bool,
    compositor: CompositorState,
    layer_shell: smithay::wayland::shell::wlr_layer::WlrLayerShellState,
    screen: Option<lock::Screen>,
    lock_manager: smithay::wayland::session_lock::SessionLockManagerState,
    panels: layer::Panels,
    shell: XdgShellState,
    decorations: decoration::Decorations,
    shm: ShmState,
    seats: SeatState<Self>,
    keyboard: KeyboardHandle<Self>,
    intercepted: Vec<Keycode>,
    settings: config::Keyboard,
    display: std::path::PathBuf,
    children: launch::Launcher,
    seat: smithay::input::Seat<Self>,
    deferred: std::collections::VecDeque<keyboard::Deferred>,
    pointer: pointer::Pointer,
    cursor: cursor::Cursor,
    popups: popup::Popups,
    stack: Vec<wadi::layout::WindowId>,
    presented: Vec<render::Placement>,
    scratch: Vec<render::Placement>,
    /// The presented ones.
    shadows: Vec<render::Shadow>,
    blur: blur::Blur,
    #[cfg(feature = "nested-fixture")]
    counts: fixture::Counts,
    active: bool,
    management: Management,
    engine: wm::Manager,
    retired: Option<std::process::Child>,

    worker_ready: bool,
    next_id: u64,
    clipboard: clipboard::Clipboard,
    captures: capture::Captures,
    held: Option<keyboard::Held>,
    swipe: Option<gesture::Swipe>,
    touchpad: gesture::Touchpads,
    idle: idle::Idle,
    away: away::Away,
    helper: helper::Helper,
    lid: lid::Lid,
    activation: activation::Activation,
    /// What apps were told that they can ask.
    abilities: wadi::wm::Abilities,
    windows: windows::Windows,
    workspaces: workspaces::Workspaces,
    x11: x11::X11,
    power: power::Power,
    autostarted: bool,
    buffers: dmabuf::Buffers,
    handle: smithay::reexports::wayland_server::DisplayHandle,
    outputs: outputs::Outputs,
    mapped: std::collections::BTreeMap<wadi::layout::WindowId, manager::View>,
    dirty: bool,
    frames: pacing::Frames,
    stop: bool,
    #[cfg(feature = "direct-input")]
    flip_ready: bool,
    #[cfg(feature = "direct-input")]
    rescan: bool,
    /// The seat manager returned the devices.
    #[cfg(feature = "direct-input")]
    seat_returned: bool,
    /// Whether this host switches consoles, and to which one it should now.
    #[cfg(feature = "direct-input")]
    seated: bool,
    /// Runs in the console of a real computer, not in a window or the guest.
    owns_console: bool,
    #[cfg(feature = "direct-input")]
    console: Option<i32>,
    #[cfg(feature = "direct-input")]
    display_probe: Option<lab::Probe>,
    covers: Vec<(wadi::desktop::OutputId, wadi::layout::WindowId)>,
}

impl Host {
    fn event(&mut self, event: WinitEvent) {
        match event {
            WinitEvent::CloseRequested => self.stop = true,
            WinitEvent::Resized { size, .. } => self.resize(size),
            WinitEvent::Redraw => {
                trace_frame!(self, "opportunity {}", self.frames.exposed());
                self.frames.ready();
            }
            WinitEvent::Focus(active) => self.activate(active),
            WinitEvent::Input(event) => {
                self.idle.touched = true;
                self.input(event);
            }
        }
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut mode = None;
    let mut path = None;
    let mut worker = false;
    #[cfg(feature = "direct-input")]
    let mut place = None;
    #[cfg(feature = "direct-input")]
    let mut renderer = None;
    #[cfg(not(feature = "direct-input"))]
    let virtual_input = false;
    let mut defaults = false;
    let mut setup = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            #[cfg(feature = "direct-input")]
            Some("--virtual-input") if place.is_none() => place = Some(lab::Place::Guest),
            #[cfg(feature = "direct-input")]
            Some("--seat") if place.is_none() => place = Some(lab::Place::GuestSeat),
            #[cfg(feature = "direct-input")]
            Some("--tty") if place.is_none() => place = Some(lab::Place::Console),
            #[cfg(feature = "direct-input")]
            Some(arg) if renderer.is_none() && arg.starts_with("--renderer=") => {
                renderer = Some(kms::Choice::parse(arg).ok_or("renderer is auto, gles or pixman")?)
            }
            Some("--config") if path.is_none() => {
                path = Some(std::path::PathBuf::from(
                    args.next().ok_or("missing configuration path")?,
                ))
            }
            Some("--wm-mode=embedded") if mode.is_none() => mode = Some(true),
            Some("--wm-mode=ipc") if mode.is_none() => mode = Some(false),
            Some("--internal-worker") if mode.is_none() => worker = true,
            Some("--defaults") if worker => defaults = true,
            Some("--setup") if worker && setup.is_none() => {
                let mut name = || args.next()?.into_string().ok();
                let names = name().zip(name());
                let (named, running) = names.ok_or("missing setup names")?;
                setup = Some(config::Setup { named, running });
            }
            _ => {
                return Err(
                    "usage: wadi-nested [--tty] [--wm-mode=ipc|--wm-mode=embedded] [--config FILE]"
                        .into(),
                );
            }
        }
    }
    if worker {
        return wm::serve(path.as_deref(), defaults, setup);
    }
    let embedded = mode.unwrap_or(false);
    #[cfg(feature = "direct-input")]
    let virtual_input = place.is_some();
    #[cfg(feature = "direct-input")]
    let guest = virtual_input && place != Some(lab::Place::Console);
    #[cfg(not(feature = "direct-input"))]
    let guest = false;
    if guest && path.is_some() {
        return Err("virtual input requires the lab defaults".into());
    }
    let mut display = Display::<Host>::new()?;
    let mut handle = display.handle();
    let mut event_loop = EventLoop::<Host>::try_new()?;
    let sources = event_loop.handle();
    #[cfg(feature = "direct-input")]
    if renderer.is_some() && !virtual_input {
        return Err("--renderer applies only to a direct display".into());
    }
    let mut backend = Backend::new(
        &sources,
        #[cfg(feature = "direct-input")]
        (renderer.unwrap_or_default(), place),
    )?;
    // A wrong path is a mistake in the command, not in a configuration.
    if let Some(path) = path.as_deref().filter(|path| !path.exists()) {
        return Err(format!("{} not found", path.display()).into());
    }
    let mut engine = wm::Manager::new(embedded, path.as_deref())?;
    let mut seats = SeatState::new();
    let mut seat = seats.new_wl_seat(&handle, if virtual_input { "virtual" } else { "nested" });
    // A direct display reports when each head finished a frame. Winit exposes
    // no such feedback for the submitted surface. There only the private test
    // harness can observe the entire parent framebuffer.
    #[cfg(feature = "nested-fixture")]
    let can_lock = virtual_input || fixture::lock_observer();
    #[cfg(not(feature = "nested-fixture"))]
    let can_lock = virtual_input;
    let settings = config::Keyboard::default();
    let mut state = Host {
        watch: watch::Watch::new(sources.clone()),
        panel: Default::default(),
        gave_up: false,
        compositor: CompositorState::new::<Host>(&handle),
        layer_shell: smithay::wayland::shell::wlr_layer::WlrLayerShellState::new::<Host>(&handle),
        screen: None,
        lock_manager: smithay::wayland::session_lock::SessionLockManagerState::new::<Host, _>(
            &handle,
            move |_| can_lock,
        ),
        panels: Default::default(),
        decorations: decoration::Decorations::new(
            &handle,
            engine.title_bars.take().unwrap_or_default(),
        ),
        shell: XdgShellState::new_with_capabilities::<Host>(
            &handle,
            maximize::capabilities(engine.abilities),
        ),
        shm: ShmState::new::<Host>(&handle, vec![]),
        keyboard: seat.add_keyboard(
            Default::default(),
            settings.typing_delay,
            settings.typing_rate,
        )?,
        pointer: pointer::Pointer::new(seat.add_pointer()),
        cursor: cursor::Cursor::new(virtual_input),
        popups: Default::default(),
        seat,
        deferred: Default::default(),
        stack: Vec::new(),
        presented: Vec::new(),
        scratch: Vec::new(),
        shadows: Vec::new(),
        blur: Default::default(),
        #[cfg(feature = "nested-fixture")]
        counts: Default::default(),
        active: false,
        management: Management::Running,
        abilities: engine.abilities,
        engine,
        worker_ready: false,

        retired: None,
        next_id: 0,
        intercepted: Vec::new(),
        settings,
        display: Default::default(),
        children: Default::default(),
        seats,
        clipboard: clipboard::Clipboard::new(&handle),
        captures: capture::Captures::new(&handle),
        held: None,
        swipe: None,
        touchpad: Default::default(),
        idle: idle::Idle::new(&handle, event_loop.handle()),
        away: away::Away::new(virtual_input),
        helper: helper::Helper::new(event_loop.handle()),
        lid: Default::default(),
        activation: activation::Activation::new(&handle),
        windows: windows::Windows::new(&handle),
        workspaces: workspaces::Workspaces::new(&handle),
        x11: x11::X11::new(event_loop.handle()),
        power: power::Power::new(&handle, virtual_input),
        autostarted: false,
        buffers: dmabuf::Buffers::new(),
        handle: handle.clone(),
        outputs: outputs::Outputs::new(handle.clone()),
        mapped: Default::default(),
        dirty: true,
        frames: Default::default(),
        stop: false,
        #[cfg(feature = "direct-input")]
        flip_ready: false,
        #[cfg(feature = "direct-input")]
        rescan: true,
        #[cfg(feature = "direct-input")]
        seat_returned: false,
        owns_console: virtual_input && !guest,
        #[cfg(feature = "direct-input")]
        seated: place.is_some_and(|p| p != lab::Place::Guest),
        #[cfg(feature = "direct-input")]
        console: None,
        #[cfg(feature = "direct-input")]
        display_probe: None,
        covers: Vec::new(),
    };
    let runtime = tempfile::Builder::new()
        .prefix("wadi-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in("/tmp")?;
    let path = runtime.path().join("wayland-0");
    let socket = ListeningSocket::bind_absolute(path.clone())?;
    state.display = path.clone();
    sources.insert_source(
        Generic::new(socket, Interest::READ, Mode::Level),
        move |_, socket, _| {
            if let Some(stream) = socket.accept()? {
                handle.insert_client(stream, Arc::new(protocol::ClientState::default()))?;
            }
            Ok(PostAction::Continue)
        },
    )?;
    // An embedded window manager can already fail here, and a program tells of it.
    match &mut backend {
        Backend::Window(window) => state.resize(window.window_size()),
        #[cfg(feature = "direct-input")]
        Backend::Lab(lab) => lab.resume(&mut state, &sources)?,
    }
    smithay::wayland::cursor_shape::CursorShapeManagerState::new::<Host>(&display.handle());
    smithay::wayland::output::OutputManagerState::new_with_xdg_output::<Host>(&display.handle());
    smithay::wayland::pointer_gestures::PointerGesturesState::new::<Host>(&display.handle());
    pointer::constraint::offer(&display.handle());
    smithay::wayland::viewporter::ViewporterState::new::<Host>(&display.handle());
    smithay::wayland::fractional_scale::FractionalScaleManagerState::new::<Host>(&display.handle());
    // Keep mutable dispatch outside callbacks so one wake yields at most one submission.
    let fd = display.as_fd().try_clone_to_owned()?;
    sources.insert_source(Generic::new(fd, Interest::READ, Mode::Level), |_, _, _| {
        Ok(PostAction::Continue)
    })?;
    let (rx, tx) = UnixStream::pair()?;
    pipe::register(SIGINT, tx.try_clone()?)?;
    pipe::register(SIGTERM, tx)?;
    sources.insert_source(
        Generic::new(rx, Interest::READ, Mode::Level),
        |_, _, host| {
            host.stop = true;
            Ok(PostAction::Remove)
        },
    )?;
    let (rx, tx) = UnixStream::pair()?;
    pipe::register(SIGCHLD, tx)?;
    sources.insert_source(
        Generic::new(rx, Interest::READ, Mode::Level),
        |_, pipe, host| {
            use std::io::Read;
            let _ = (&**pipe).read(&mut [0; 64])?;
            host.reap();
            Ok(PostAction::Continue)
        },
    )?;
    #[cfg(feature = "nested-fixture")]
    if !virtual_input {
        fixture::register(&sources)?;
    }
    if let Some(renderer) = backend.gles() {
        state.offer_dmabuf(renderer)?;
    }
    println!("WAYLAND_DISPLAY={}", path.display());
    let start = Instant::now();
    let mut registration = None;
    loop {
        if !state.managed()
            && let Some(token) = registration.take()
        {
            sources.remove(token);
            state.worker_ready = false;
        }

        if registration.is_none()
            && let Some(socket) = state.engine.socket()
        {
            registration = Some(sources.insert_source(
                Generic::new(socket.try_clone()?, Interest::READ, Mode::Level),
                |_, _, host| {
                    host.worker_ready = true;
                    Ok(PostAction::Continue)
                },
            )?);
        }
        let mut timeout = state.engine.timeout();
        for wait in [
            state.hold_timeout(),
            state.away_timeout(),
            state.watch_timeout(),
        ]
        .into_iter()
        .flatten()
        {
            timeout = Some(timeout.map_or(wait, |other| other.min(wait)));
        }
        let wait = match &backend {
            Backend::Window(window)
                if (state.dirty || state.cursor.changed) && !window.window_size().is_empty() =>
            {
                state.frames.request(window.window())
            }
            Backend::Window(_) => None,
            #[cfg(feature = "direct-input")]
            Backend::Lab(lab) => lab.timeout(state.dirty || state.cursor.changed, state.stop)?,
        };
        if let Some(wait) = wait {
            timeout = Some(timeout.map_or(wait, |other| other.min(wait)));
        }
        #[cfg(feature = "nested-fixture")]
        {
            state.counts.deadlines += u64::from(timeout.is_some());
        }
        timed!(state, dispatch, event_loop.dispatch(timeout, &mut state))?;
        #[cfg(feature = "nested-fixture")]
        {
            state.counts.wakes += 1;
        }
        #[cfg(feature = "direct-input")]
        if let Backend::Lab(lab) = &mut backend {
            lab.update(&mut state, &sources, start)?;
            if state.stop && lab.draining() {
                continue;
            }
        }
        if state.stop {
            break;
        }
        timed!(state, clients, display.dispatch_clients(&mut state))?;
        if state.dmabufs_waiting()
            && let Some(renderer) = backend.gles()
        {
            state.import_dmabufs(renderer);
        }
        // Retire destroyed surfaces before accepting a simultaneously ready reply.
        if std::mem::take(&mut state.worker_ready) && state.managed() {
            let result = timed!(state, policy, state.engine.receive());
            trace_frame!(state, "reply {:?}", state.engine.completed);
            state.apply_result(result);
            state.deliver_keys();
        }
        state.apply_activation();
        state.answer_apps();
        state.apply_idle();
        state.apply_x11();
        state.apply_watch();
        state.autostart();
        state.run_away();
        // After input and replies, so a release always comes first.
        state.repeat_held();
        if state.engine.overdue() {
            state.failed("worker reply timed out");
        }
        if let Management::Replacing(restart) = state.management {
            if let Some(token) = registration.take() {
                sources.remove(token);
            }
            state.recover_manager(embedded, restart);
        }
        if matches!(backend, Backend::Window(_)) {
            state.rescale();
        }
        display.flush_clients()?;
        match &backend {
            Backend::Window(window) => state.cursor.sync_window(window.window()),
            #[cfg(feature = "direct-input")]
            Backend::Lab(_) => {}
        }
        match &mut backend {
            Backend::Window(window)
                if state.frames.take_ready() && !window.window_size().is_empty() =>
            {
                #[cfg(feature = "nested-fixture")]
                {
                    state.counts.redraws += 1;
                    trace_frame!(state, "redraw");
                }
                state.dirty = false;
                state.cursor.changed = false;
                timed!(state, render, state.render(window, start))?;
                display.flush_clients()?;
            }
            Backend::Window(_) => {}
            #[cfg(feature = "direct-input")]
            Backend::Lab(lab) => lab.draw(&mut state)?,
        }
        if state.captures.waiting(&state.outputs.heads) {
            match &mut backend {
                Backend::Window(window) => {
                    state.capture::<_, GlesRenderbuffer>(window.renderer());
                }
                #[cfg(feature = "direct-input")]
                Backend::Lab(lab) => match lab.painter() {
                    kms::Painter::Pixman(pixman) => state.capture(&mut **pixman),
                    kms::Painter::Gles(gpu) => {
                        state.capture::<_, GlesRenderbuffer>(gpu.renderer_mut());
                    }
                },
            }
            display.flush_clients()?;
        }
        state.update_idle();
        state.answer_sleep();
        state.tell_windows();
        state.tell_workspaces();
        display.flush_clients()?;
    }
    if let Some(mut child) = state.retired.take() {
        let _ = child.wait();
    }
    Ok(())
}

enum Backend {
    Window(Box<winit::WinitGraphicsBackend<GlesRenderer>>),
    #[cfg(feature = "direct-input")]
    Lab(Box<lab::Lab>),
}

impl Backend {
    fn gles(&mut self) -> Option<&mut GlesRenderer> {
        match self {
            Self::Window(window) => Some(window.renderer()),
            #[cfg(feature = "direct-input")]
            Self::Lab(lab) => lab.gles(),
        }
    }

    fn new(
        sources: &smithay::reexports::calloop::LoopHandle<'_, Host>,
        #[cfg(feature = "direct-input")] (renderer, place): (kms::Choice, Option<lab::Place>),
    ) -> Result<Self> {
        #[cfg(feature = "direct-input")]
        if let Some(place) = place {
            return Ok(Self::Lab(Box::new(lab::Lab::new(
                sources, renderer, place,
            )?)));
        }
        #[cfg(feature = "nested-fixture")]
        let probe = fixture::renderer_probe();
        let (backend, events) = winit::init_from_attributes::<GlesRenderer>(
            Window::default_attributes().with_title("Wadi nested"),
        )?;
        #[cfg(feature = "nested-fixture")]
        drop(probe);
        sources
            .insert_source(events, |event, _, host| host.event(event))
            .map_err(|e| e.error)?;
        Ok(Self::Window(Box::new(backend)))
    }
}
