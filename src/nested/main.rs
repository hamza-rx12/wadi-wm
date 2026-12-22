//! Private, single-output Wayland development host.
//! Protocol plumbing adapted from Smithay's minimal example (see LICENSE.smithay).
macro_rules! diagnostic {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr().lock(), $($arg)*);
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

mod clipboard;
#[cfg(feature = "nested-fixture")]
mod fixture;
mod keyboard;
mod layer;
mod lock;
mod manager;
mod pacing;
mod pointer;
mod popup;
mod protocol;
mod render;
mod wm;

use signal_hook::{
    consts::{SIGCHLD, SIGINT, SIGTERM},
    low_level::pipe,
};
use smithay::{
    backend::{
        renderer::gles::GlesRenderer,
        winit::{self, WinitEvent},
    },
    input::{
        SeatState,
        keyboard::{KeyboardHandle, Keycode},
    },
    output::{Mode as OutputMode, Output, PhysicalProperties, Subpixel},
    reexports::{
        calloop::{EventLoop, Interest, Mode, PostAction, generic::Generic},
        wayland_server::{Display, ListeningSocket},
        winit::window::Window,
    },
    utils::{Physical, Size},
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
    Replacing,
    Fallback,
    Stopped,
}

struct Host {
    compositor: CompositorState,
    layer_shell: smithay::wayland::shell::wlr_layer::WlrLayerShellState,
    screen: Option<lock::Screen>,
    lock_manager: smithay::wayland::session_lock::SessionLockManagerState,
    panels: layer::Panels,
    shell: XdgShellState,
    shm: ShmState,
    seats: SeatState<Self>,
    keyboard: KeyboardHandle<Self>,
    intercepted: Vec<Keycode>,
    seat: smithay::input::Seat<Self>,
    deferred: std::collections::VecDeque<keyboard::Deferred>,
    pointer: pointer::Pointer,
    popups: popup::Popups,
    stack: Vec<wadi::layout::WindowId>,
    presented: Vec<render::Placement>,
    scratch: Vec<render::Placement>,
    #[cfg(feature = "nested-fixture")]
    counts: fixture::Counts,
    active: bool,
    management: Management,
    engine: wm::Manager,
    retired: Option<std::process::Child>,

    worker_ready: bool,
    next_id: u64,
    clipboard: clipboard::Clipboard,
    output: Output,
    mapped: std::collections::BTreeMap<wadi::layout::WindowId, manager::View>,
    dirty: bool,
    frames: pacing::Frames,
    stop: bool,
}

impl Host {
    fn resize(&mut self, size: Size<i32, Physical>) {
        if size.is_empty() {
            return;
        }
        let mode = OutputMode { size, refresh: 0 };
        let old = self.output.current_mode();
        if old == Some(mode) {
            return;
        }
        self.output
            .change_current_state(Some(mode), None, None, None);
        self.output.set_preferred(mode);
        if let Some(old) = old {
            self.output.delete_mode(old);
        }
        if let Some(screen) = &mut self.screen {
            screen.resize(size.w, size.h);
        }
        self.end_drag();
        self.frames.full = true;
        self.output_changed(size, old.is_none());
        self.dirty = true;
    }
    fn event(&mut self, event: WinitEvent) {
        match event {
            WinitEvent::CloseRequested => self.stop = true,
            WinitEvent::Resized { size, .. } => self.resize(size),
            WinitEvent::Redraw => self.frames.ready(),
            WinitEvent::Focus(active) => self.activate(active),
            WinitEvent::Input(event) => self.input(event),
        }
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut mode = None;
    let mut path = None;
    let mut worker = false;
    let mut defaults = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--config") if path.is_none() => {
                path = Some(std::path::PathBuf::from(
                    args.next().ok_or("missing configuration path")?,
                ))
            }
            Some("--wm-mode=embedded") if mode.is_none() => mode = Some(true),
            Some("--wm-mode=ipc") if mode.is_none() => mode = Some(false),
            Some("--internal-worker") if mode.is_none() => worker = true,
            Some("--defaults") if worker => defaults = true,
            _ => {
                return Err(
                    "usage: wadi-nested [--wm-mode=ipc|--wm-mode=embedded] [--config FILE]".into(),
                );
            }
        }
    }
    if worker {
        return wm::serve(path.as_deref(), defaults);
    }
    let embedded = mode.unwrap_or(false);
    let engine = wm::Manager::new(embedded, path.as_deref())?;
    let mut display = Display::<Host>::new()?;
    let mut handle = display.handle();
    let (mut backend, events) = winit::init_from_attributes::<GlesRenderer>(
        Window::default_attributes().with_title("Wadi nested"),
    )?;
    let output = Output::new(
        "nested".into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "Wadi".into(),
            model: "winit".into(),
        },
    );
    output.create_global::<Host>(&handle);
    let mut seats = SeatState::new();
    let mut seat = seats.new_wl_seat(&handle, "nested");
    let mut state = Host {
        compositor: CompositorState::new::<Host>(&handle),
        layer_shell: smithay::wayland::shell::wlr_layer::WlrLayerShellState::new::<Host>(&handle),
        screen: None,
        lock_manager: smithay::wayland::session_lock::SessionLockManagerState::new::<Host, _>(
            &handle,
            |_| true,
        ),
        panels: Default::default(),
        shell: XdgShellState::new::<Host>(&handle),
        shm: ShmState::new::<Host>(&handle, vec![]),
        keyboard: seat.add_keyboard(Default::default(), 400, 25)?,
        pointer: pointer::Pointer::new(seat.add_pointer()),
        popups: Default::default(),
        seat,
        deferred: Default::default(),
        stack: Vec::new(),
        presented: Vec::new(),
        scratch: Vec::new(),
        #[cfg(feature = "nested-fixture")]
        counts: Default::default(),
        active: false,
        management: Management::Running,
        engine,
        worker_ready: false,

        retired: None,
        next_id: 0,
        intercepted: Vec::new(),
        seats,
        clipboard: clipboard::Clipboard::new(&handle),
        output,
        mapped: Default::default(),
        dirty: true,
        frames: Default::default(),
        stop: false,
    };
    state.resize(backend.window_size());
    let runtime = tempfile::Builder::new()
        .prefix("wadi-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in("/tmp")?;
    let path = runtime.path().join("wayland-0");
    let socket = ListeningSocket::bind_absolute(path.clone())?;
    let mut event_loop = EventLoop::<Host>::try_new()?;
    let sources = event_loop.handle();
    sources
        .insert_source(events, |event, _, host| host.event(event))
        .map_err(|e| e.error)?;
    sources.insert_source(
        Generic::new(socket, Interest::READ, Mode::Level),
        move |_, socket, _| {
            if let Some(stream) = socket.accept()? {
                handle.insert_client(stream, Arc::new(protocol::ClientState::default()))?;
            }
            Ok(PostAction::Continue)
        },
    )?;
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
    if !embedded {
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
    }
    #[cfg(feature = "nested-fixture")]
    fixture::register(&sources)?;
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
        if state.dirty
            && !backend.window_size().is_empty()
            && let Some(wait) = state.frames.request(backend.window())
        {
            timeout = Some(timeout.map_or(wait, |other| other.min(wait)));
        }
        #[cfg(feature = "nested-fixture")]
        {
            state.counts.deadlines += u64::from(timeout.is_some());
        }
        event_loop.dispatch(timeout, &mut state)?;
        #[cfg(feature = "nested-fixture")]
        {
            state.counts.wakes += 1;
        }
        if state.stop {
            break;
        }
        display.dispatch_clients(&mut state)?;
        // Retire destroyed surfaces before accepting a simultaneously ready reply.
        if std::mem::take(&mut state.worker_ready) && state.managed() {
            let result = state.engine.receive();
            state.apply_result(result);
            state.deliver_keys();
        }
        if state.engine.timeout().is_some_and(|time| time.is_zero()) {
            state.failed("worker reply timed out");
        }
        if state.management == Management::Replacing {
            if let Some(token) = registration.take() {
                sources.remove(token);
            }
            state.recover_manager(embedded);
        }
        display.flush_clients()?;
        if state.frames.take_ready() && !backend.window_size().is_empty() {
            #[cfg(feature = "nested-fixture")]
            {
                state.counts.redraws += 1;
            }
            state.dirty = false;
            state.render(&mut backend, start)?;
            display.flush_clients()?;
        }
    }
    if let Some(mut child) = state.retired.take() {
        let _ = child.wait();
    }
    Ok(())
}
