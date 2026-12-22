//! Private, single-output Wayland development host.
//! Protocol plumbing adapted from Smithay's minimal example (see LICENSE.smithay).
#[cfg(feature = "nested-fixture")]
mod fixture;
mod keyboard;
mod manager;
mod pointer;
mod protocol;
mod render;

use signal_hook::{
    consts::{SIGINT, SIGTERM},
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
    wayland::{
        compositor::CompositorState, selection::data_device::DataDeviceState,
        shell::xdg::XdgShellState, shm::ShmState,
    },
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

struct Host {
    compositor: CompositorState,
    shell: XdgShellState,
    shm: ShmState,
    seats: SeatState<Self>,
    keyboard: KeyboardHandle<Self>,
    intercepted: Vec<Keycode>,
    pointer: pointer::Pointer,
    presented: Vec<render::Placement>,
    #[cfg(feature = "nested-fixture")]
    counts: fixture::Counts,
    active: bool,
    managed: bool,
    engine: wadi::wm::Engine<wadi::desktop::Scrolling>,
    next_id: u64,
    data_device: DataDeviceState,
    output: Output,
    mapped: std::collections::BTreeMap<wadi::layout::WindowId, manager::View>,
    dirty: bool,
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
        self.end_drag();
        self.output_changed(size, old.is_none());
        self.dirty = true;
    }
    fn event(&mut self, event: WinitEvent) {
        match event {
            WinitEvent::CloseRequested => self.stop = true,
            WinitEvent::Resized { size, .. } => self.resize(size),
            WinitEvent::Redraw => self.dirty = true,
            WinitEvent::Focus(active) => self.activate(active),
            WinitEvent::Input(event) => self.input(event),
        }
    }
}

fn main() -> Result<()> {
    if !std::env::args_os().skip(1).eq(["--wm-mode=embedded"]) {
        return Err("usage: wadi-nested --wm-mode=embedded".into());
    }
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
        shell: XdgShellState::new::<Host>(&handle),
        shm: ShmState::new::<Host>(&handle, vec![]),
        keyboard: seat.add_keyboard(Default::default(), 400, 25)?,
        pointer: pointer::Pointer::new(seat.add_pointer()),
        presented: Vec::new(),
        #[cfg(feature = "nested-fixture")]
        counts: Default::default(),
        active: false,
        managed: true,
        engine: Default::default(),
        next_id: 0,
        intercepted: Vec::new(),
        seats,
        data_device: DataDeviceState::new::<Host>(&handle),
        output,
        mapped: Default::default(),
        dirty: true,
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
    #[cfg(feature = "nested-fixture")]
    fixture::register(&sources)?;
    println!("WAYLAND_DISPLAY={}", path.display());
    let start = Instant::now();
    loop {
        event_loop.dispatch(None, &mut state)?;
        if state.stop {
            break;
        }
        display.dispatch_clients(&mut state)?;
        display.flush_clients()?;
        if state.dirty && !backend.window_size().is_empty() {
            state.render(&mut backend, start)?;
            state.dirty = false;
            display.flush_clients()?;
        }
    }
    Ok(())
}
